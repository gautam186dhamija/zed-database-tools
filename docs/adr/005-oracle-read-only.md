# ADR-005: Read-only mode for Oracle

**Status:** Accepted · extends [ADR-003](003-read-only-enforcement.md)

## Context
ADR-003 puts a guard in front of a server-side read-only mode. Tried against Oracle 23.26:

| Attempt, inside `SET TRANSACTION READ ONLY` | Result |
|---|---|
| `INSERT`, `UPDATE`, `DELETE`, `SELECT … FOR UPDATE` | Refused |
| A block that commits, then inserts | **Writes** |
| A function in a `SELECT` using an autonomous transaction | **Writes** |
| DDL (commits first), then writes | **Writes** |
| `LOCK TABLE`, `ALTER SESSION` | Allowed |

`ALTER SESSION SET READ_ONLY = TRUE` (Oracle 23, no special right needed) refuses all of these. PL/SQL can switch it
off, but not while a read-only transaction is open in the same transaction context. An autonomous transaction has its
own context, so a function written for the purpose can switch it off there and write.

## Decision
- Set both, before **every** statement outside the user's transaction, so one lifted by a statement is restored.
- End each with the client library's rollback: in a read-only session the server refuses `ROLLBACK` as SQL.
- The user's own transaction is made read-only, whatever it asked for. Savepoints are refused.
- Oracle's guard is stricter than the others: no PL/SQL at all, and package calls only from a short list.
- Before Oracle 23, connect, but say in every result header that read-only relies on the guard.
- Document that only an account without write rights, direct or through code it may execute, is a guarantee.

## Consequences
- Read-only mode for Oracle prevents mistakes, not a hostile function already in the database.
- Harmless PL/SQL and less common package functions are refused while read-only.
- `DBMS_METADATA.GET_DDL` fails in a read-only session, so schema reading must build definitions from catalog views.
- Whether 19c behaves as described is untested: no 19c server was available.
