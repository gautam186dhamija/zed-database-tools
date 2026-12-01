use std::{collections::HashMap, path::PathBuf, sync::Arc};

use tokio::sync::RwLock;
use tower_lsp_server::{Client, LanguageServer, LspService, Server, jsonrpc, ls_types::*};
use zed_db_client_core::Client as DaemonClient;
use zed_db_proto::{Catalog, ClientKind, Dialect, paths::Paths};

use crate::{actions, position, probes, run_action, schema};

struct Document {
    dialect: Dialect,
    /// Length of line 0 in UTF-16 units, the LSP position encoding.
    first_line_len: u32,
    text: Arc<str>,
}

impl Document {
    fn new(dialect: Dialect, text: &str) -> Self {
        let first_line = text.lines().next().unwrap_or_default();
        Self {
            dialect,
            first_line_len: u32::try_from(first_line.encode_utf16().count()).unwrap_or(u32::MAX),
            text: text.into(),
        }
    }
}

struct Backend {
    client: Client,
    paths: Paths,
    documents: RwLock<HashMap<Uri, Document>>,
    daemon_status: Arc<RwLock<String>>,
    workspace: RwLock<Option<PathBuf>>,
    catalogs: schema::Catalogs,
    /// The last reason completion had no schema, to log each only once.
    schema_problem: RwLock<Option<String>>,
}

fn item_kind(kind: zed_db_sql_assist::Kind) -> CompletionItemKind {
    use zed_db_sql_assist::Kind;
    match kind {
        Kind::Join => CompletionItemKind::SNIPPET,
        Kind::Column => CompletionItemKind::FIELD,
        Kind::Alias => CompletionItemKind::VARIABLE,
        Kind::With | Kind::Table => CompletionItemKind::CLASS,
        Kind::View => CompletionItemKind::INTERFACE,
        Kind::Schema => CompletionItemKind::MODULE,
        Kind::Function => CompletionItemKind::FUNCTION,
        Kind::Keyword => CompletionItemKind::KEYWORD,
    }
}

impl Backend {
    async fn catalog(&self, uri: &Uri, text: &str, dialect: Dialect) -> Option<Arc<Catalog>> {
        let file = uri.to_file_path()?;
        let workspace = self.workspace.read().await.clone();
        let (catalog, problem) = match schema::key_for(&file, text, workspace.as_deref(), dialect) {
            Err(problem) => (None, Some(problem)),
            Ok(key) => match self.catalogs.get(&self.paths, &key).await {
                Some(catalog) => (Some(catalog), None),
                None => (
                    None,
                    Some(
                        "the schema is not loaded yet: run a statement with ▶, \
                         or run `zed-db schema`"
                            .to_owned(),
                    ),
                ),
            },
        };
        let mut last = self.schema_problem.write().await;
        if *last != problem {
            if let Some(problem) = &problem {
                self.client
                    .log_message(MessageType::WARNING, format!("completion: {problem}"))
                    .await;
            }
            *last = problem;
        }
        catalog
    }
}

/// Serves the language server protocol on stdin/stdout.
pub async fn run(paths: Paths) {
    let (service, socket) = LspService::new(|client| Backend {
        client,
        paths,
        documents: RwLock::default(),
        daemon_status: Arc::new(RwLock::new("○ database daemon starting".into())),
        workspace: RwLock::default(),
        catalogs: schema::Catalogs::default(),
        schema_problem: RwLock::default(),
    });
    Server::new(tokio::io::stdin(), tokio::io::stdout(), socket)
        .serve(service)
        .await;
}

impl LanguageServer for Backend {
    async fn initialize(&self, params: InitializeParams) -> jsonrpc::Result<InitializeResult> {
        #[allow(deprecated)] // `root_uri` is the fallback for older clients.
        let root = params
            .workspace_folders
            .and_then(|folders| folders.into_iter().next())
            .map(|folder| folder.uri)
            .or(params.root_uri);
        *self.workspace.write().await =
            root.and_then(|uri| uri.to_file_path().map(|path| path.into_owned()));
        Ok(InitializeResult {
            server_info: Some(ServerInfo {
                name: "database-tools".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                completion_provider: Some(CompletionOptions {
                    trigger_characters: Some(vec![".".into()]),
                    ..Default::default()
                }),
                inlay_hint_provider: Some(OneOf::Left(true)),
                code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
                workspace_symbol_provider: Some(OneOf::Left(true)),
                execute_command_provider: Some(ExecuteCommandOptions {
                    commands: vec![
                        probes::SHOW_DOCUMENT_COMMAND.into(),
                        run_action::COMMAND.into(),
                    ],
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        let client = self.client.clone();
        let paths = self.paths.clone();
        let status = Arc::clone(&self.daemon_status);
        // In the background, so a slow daemon never delays the editor.
        tokio::spawn(async move {
            let connected = match std::env::current_exe() {
                Ok(executable) => {
                    DaemonClient::connect_or_start(&paths, ClientKind::Lsp, &executable).await
                }
                Err(error) => Err(error.into()),
            };
            let (text, level, message) = match connected {
                Ok(daemon) => (
                    format!("● database daemon {}", daemon.daemon_version),
                    MessageType::INFO,
                    format!("connected to daemon, pid {}", daemon.daemon_pid),
                ),
                Err(error) => (
                    "○ database daemon unavailable".to_owned(),
                    MessageType::ERROR,
                    format!("cannot reach daemon: {error:#}"),
                ),
            };
            *status.write().await = text;
            client.log_message(level, message).await;
            if let Err(error) = client.inlay_hint_refresh().await {
                client
                    .log_message(MessageType::WARNING, format!("probe V3 refresh: {error}"))
                    .await;
            }
        });
    }

    async fn shutdown(&self) -> jsonrpc::Result<()> {
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let document = params.text_document;
        let dialect = Dialect::from_language(&document.language_id).unwrap_or(Dialect::Postgres);
        self.documents
            .write()
            .await
            .insert(document.uri, Document::new(dialect, &document.text));
    }

    async fn did_change(&self, mut params: DidChangeTextDocumentParams) {
        let Some(change) = params.content_changes.pop() else {
            return;
        };
        if let Some(document) = self
            .documents
            .write()
            .await
            .get_mut(&params.text_document.uri)
        {
            *document = Document::new(document.dialect, &change.text);
        }
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        self.documents
            .write()
            .await
            .remove(&params.text_document.uri);
    }

    async fn completion(
        &self,
        params: CompletionParams,
    ) -> jsonrpc::Result<Option<CompletionResponse>> {
        let at = params.text_document_position;
        let Some((dialect, text)) = self
            .documents
            .read()
            .await
            .get(&at.text_document.uri)
            .map(|document| (document.dialect, Arc::clone(&document.text)))
        else {
            return Ok(None);
        };
        let catalog = self.catalog(&at.text_document.uri, &text, dialect).await;
        let offset = position::offset(&text, at.position);
        let completion = zed_db_sql_assist::complete(&text, offset, dialect, catalog.as_deref());
        let replace = Range::new(
            position::position(&text, completion.replace.start),
            position::position(&text, completion.replace.end),
        );
        let mark = if dialect == Dialect::MySql { '`' } else { '"' };
        let quoted = text[completion.replace.clone()].starts_with(mark);
        let items = completion
            .items
            .into_iter()
            .enumerate()
            .map(|(index, item)| CompletionItem {
                // The editor filters against this using the replaced text.
                filter_text: Some(if quoted {
                    format!("{mark}{}{mark}", item.label)
                } else {
                    item.label.clone()
                }),
                label: item.label,
                kind: Some(item_kind(item.kind)),
                detail: Some(item.detail),
                documentation: item.documentation.map(Documentation::String),
                // Keeps the engine's order.
                sort_text: Some(format!("{index:04}")),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(
                    replace,
                    item.insert,
                ))),
                ..Default::default()
            })
            .collect();
        Ok(Some(CompletionResponse::List(CompletionList {
            is_incomplete: completion.incomplete,
            items,
        })))
    }

    async fn inlay_hint(&self, params: InlayHintParams) -> jsonrpc::Result<Option<Vec<InlayHint>>> {
        if params.range.start.line > 0 {
            return Ok(Some(Vec::new()));
        }
        let documents = self.documents.read().await;
        let Some(document) = documents.get(&params.text_document.uri) else {
            return Ok(None);
        };
        Ok(Some(vec![InlayHint {
            position: Position::new(0, document.first_line_len),
            label: InlayHintLabel::String(self.daemon_status.read().await.clone()),
            kind: None,
            text_edits: None,
            tooltip: None,
            padding_left: Some(true),
            padding_right: None,
            data: None,
        }]))
    }

    async fn code_action(
        &self,
        params: CodeActionParams,
    ) -> jsonrpc::Result<Option<CodeActionResponse>> {
        let mut all = vec![probes::show_document_action()];
        if let Some(document) = self.documents.read().await.get(&params.text_document.uri) {
            let uri = params.text_document.uri.clone();
            let (start, end) = (
                position::offset(&document.text, params.range.start),
                position::offset(&document.text, params.range.end),
            );
            let selection = Some(document.text[start..end].trim()).filter(|s| !s.is_empty());
            let (row, column) = (
                params.range.start.line + 1,
                params.range.start.character + 1,
            );
            all.push(run_action::action(
                "Database: run statement (read-only)",
                &uri,
                row,
                column,
                selection,
                run_action::Mode::Run,
            ));
            if document.dialect != Dialect::Oracle {
                all.push(run_action::action(
                    "Database: explain statement",
                    &uri,
                    row,
                    column,
                    selection,
                    run_action::Mode::Explain,
                ));
            }
            all.extend(
                actions::available(&document.text, params.range, document.dialect)
                    .into_iter()
                    .map(|action| {
                        CodeActionOrCommand::CodeAction(CodeAction {
                            title: action.title.into(),
                            kind: Some(CodeActionKind::REFACTOR),
                            edit: Some(WorkspaceEdit {
                                changes: Some(HashMap::from([(uri.clone(), vec![action.edit])])),
                                ..WorkspaceEdit::default()
                            }),
                            ..CodeAction::default()
                        })
                    }),
            );
        }
        Ok(Some(all))
    }

    async fn execute_command(
        &self,
        params: ExecuteCommandParams,
    ) -> jsonrpc::Result<Option<LSPAny>> {
        if params.command == probes::SHOW_DOCUMENT_COMMAND {
            probes::show_document(&self.client, &self.paths).await;
        } else if params.command == run_action::COMMAND {
            let dialect = match params.arguments.first().and_then(|a| a.get(0)?.as_str()) {
                Some(uri) => uri.parse::<Uri>().ok(),
                None => None,
            }
            .and_then(|uri| self.documents.try_read().ok()?.get(&uri).map(|d| d.dialect));
            let paths = self.paths.clone();
            let arguments = params.arguments;
            let result = match dialect {
                Some(dialect) => tokio::task::spawn_blocking(move || {
                    run_action::execute(&paths, dialect, &arguments)
                })
                .await
                .unwrap_or_else(|error| Err(error.to_string())),
                None => Err("the file is not open".into()),
            };
            match result {
                Ok(uri) => run_action::show(&self.client, uri).await,
                Err(error) => self.client.show_message(MessageType::ERROR, error).await,
            }
        }
        Ok(None)
    }

    async fn symbol(
        &self,
        params: WorkspaceSymbolParams,
    ) -> jsonrpc::Result<Option<WorkspaceSymbolResponse>> {
        Ok(
            probes::workspace_symbols(&self.paths, &params.query)
                .map(WorkspaceSymbolResponse::Flat),
        )
    }
}
