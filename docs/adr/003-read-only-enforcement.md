# ADR-003 — How read-only is enforced on PostgreSQL

- **Status:** Accepted
- **Date:** 2026-11-28
- **Supersedes** the PostgreSQL row of "Layer 2" in [06 §1.2](../06-read-only-and-agent-native.md).

> **`COPY`:** a read-only transaction does **not** stop `COPY … TO PROGRAM` (seen on PostgreSQL 17: it ran a
> command on the server inside `BEGIN READ ONLY`) or a `COPY` to a server file. Only the guard does, so it allows
> `COPY … TO STDOUT` alone.

## Problem
The design relied on a session-wide read-only default and called it strong. Tested on PostgreSQL 17, it is not:

```sql
SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY;
SELECT set_config('default_transaction_read_only', 'off', false);
DELETE FROM t;   -- succeeds
```

## Decision
1. **Guard** (`sql_assist::classify`). Refuses anything not recognised as reading, plus functions known to act
   outside a transaction (`set_config`, `dblink*`, advisory locks, `pg_terminate_backend`, …). It fails closed.
2. **One command per run.** Every statement is prepared first, and the server refuses to prepare more than one.
   A mistake in our statement splitter therefore cannot smuggle in a second command.
3. **A transaction around every statement:** `BEGIN READ ONLY; SELECT 1; <statement>; ROLLBACK`.
   - After a query has run, the server refuses to switch the transaction to read-write.
   - Inside a transaction block, procedures and `DO` blocks cannot commit their way out.
   - The rollback also discards settings the statement changed.
   - In a transaction the user opens, `SET TRANSACTION READ ONLY; SELECT 1` follows their `BEGIN`. `AND CHAIN` is refused.
4. The session default is still set, as a backstop.

The server takes a snapshot by itself before most commands, but not before `SET`, so the explicit `SELECT 1` matters mainly there.
In a user's transaction the daemon's transaction-state query would have the same effect; the explicit one avoids relying on that.

Allowed settings such as `search_path` run outside the wrapper, so they last.

## Verification
- `crates/drivers/tests/read_only.rs` bypasses the guard and tries to escape, with and without a user transaction.
- `crates/cli/tests/postgres.rs` hides writes and `set_config` calls inside functions.
- Removing the per-statement transaction, or its `SELECT 1`, makes these tests fail.

## What read-only does not cover
It stops writes to the database. It does **not** stop every side effect: a function the guard does not know
(an extension, or your own) may still signal sessions, call other servers or touch the server's files,
if the database user is allowed to. Temporary effects such as sequence caches or statistics are not covered either.
**The only guarantee is a database user without those rights.**

## Cost
Three extra round trips per read-only statement, and one per statement to learn the transaction state,
because the client library does not expose it.
