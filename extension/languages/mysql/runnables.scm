; A run button on each statement. Tagged tasks live in tasks.json.
; Statements inside BEGIN ... COMMIT each get their own button, matching what
; the daemon runs. Procedural blocks get none until the splitter supports them.
((program
  (statement) @run)
  (#set! tag database-tools-statement))

((program
  (transaction
    (statement) @run))
  (#set! tag database-tools-statement))
