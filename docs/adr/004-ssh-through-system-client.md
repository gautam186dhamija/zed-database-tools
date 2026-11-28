# ADR-004 — SSH tunnels use the system's `ssh`

- **Status:** Accepted
- **Date:** 2026-11-29
- **Replaces:** the `russh` choice in [HLD](../04-hld.md) §9 and [LLD](../05-lld.md) §4.8

## Decision
The daemon runs `ssh -N -L 127.0.0.1:<port>:<database>:<port>` and connects the driver to that port,
while TLS still checks the database server's own name.

## Why
- `~/.ssh/config`, the agent, hardware keys, jump hosts and `known_hosts` work exactly as the user expects.
- Host-key checking and the SSH protocol are not code this project has to get right.
- No further cryptography dependencies in the binary.

## Consequences
- **No SSH password login**, and no passphrase prompt: `ssh` runs with `BatchMode=yes`. Keys must be
  unencrypted or loaded in the agent. This does not meet the password part of acceptance criterion A08.
- An unknown host key does not prompt. The error says to connect once with `ssh`. A changed key always fails.
  A user's own SSH settings can relax these checks, as they can for `ssh` itself.
- OpenSSH must be installed. `ZED_DB_SSH` in the daemon's environment names another program.
- While a tunnel is open, other users of the same machine can reach its local port. They still need
  database credentials.
- If the daemon is killed outright, its `ssh` processes are left running.

## Safety
A project's settings can name the SSH host, so host and user names are limited to letters, digits and
`. - _ :`, may not start with `-`, and follow `--`. Some SSH configurations pass host names to a shell.
Project sources still need approval, which shows the SSH host. A saved password is tied to the SSH route.
