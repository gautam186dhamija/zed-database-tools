use std::{collections::HashMap, sync::Arc};

use tokio::sync::RwLock;
use tower_lsp_server::{Client, LanguageServer, LspService, Server, jsonrpc, ls_types::*};
use zed_db_client_core::Client as DaemonClient;
use zed_db_proto::{ClientKind, Dialect, paths::Paths};

use crate::probes;

struct Document {
    dialect: Dialect,
    /// Length of line 0 in UTF-16 units, the LSP position encoding.
    first_line_len: u32,
}

impl Document {
    fn new(dialect: Dialect, text: &str) -> Self {
        let first_line = text.lines().next().unwrap_or_default();
        Self {
            dialect,
            first_line_len: u32::try_from(first_line.encode_utf16().count()).unwrap_or(u32::MAX),
        }
    }
}

struct Backend {
    client: Client,
    paths: Paths,
    documents: RwLock<HashMap<Uri, Document>>,
    daemon_status: Arc<RwLock<String>>,
}

/// Serves the language server protocol on stdin/stdout.
pub async fn run(paths: Paths) {
    let (service, socket) = LspService::new(|client| Backend {
        client,
        paths,
        documents: RwLock::default(),
        daemon_status: Arc::new(RwLock::new("○ database daemon starting".into())),
    });
    Server::new(tokio::io::stdin(), tokio::io::stdout(), socket)
        .serve(service)
        .await;
}

impl LanguageServer for Backend {
    async fn initialize(&self, _: InitializeParams) -> jsonrpc::Result<InitializeResult> {
        Ok(InitializeResult {
            server_info: Some(ServerInfo {
                name: "database-tools".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                completion_provider: Some(CompletionOptions::default()),
                inlay_hint_provider: Some(OneOf::Left(true)),
                code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
                workspace_symbol_provider: Some(OneOf::Left(true)),
                execute_command_provider: Some(ExecuteCommandOptions {
                    commands: vec![probes::SHOW_DOCUMENT_COMMAND.into()],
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
        let uri = params.text_document_position.text_document.uri;
        let Some(dialect) = self.documents.read().await.get(&uri).map(|d| d.dialect) else {
            return Ok(None);
        };
        let items = zed_db_sql_assist::keywords(dialect)
            .map(|keyword| CompletionItem {
                label: keyword.into(),
                kind: Some(CompletionItemKind::KEYWORD),
                detail: Some("keyword".into()),
                ..Default::default()
            })
            .collect();
        Ok(Some(CompletionResponse::Array(items)))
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
        _: CodeActionParams,
    ) -> jsonrpc::Result<Option<CodeActionResponse>> {
        Ok(Some(vec![probes::show_document_action()]))
    }

    async fn execute_command(
        &self,
        params: ExecuteCommandParams,
    ) -> jsonrpc::Result<Option<LSPAny>> {
        if params.command == probes::SHOW_DOCUMENT_COMMAND {
            probes::show_document(&self.client, &self.paths).await;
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
