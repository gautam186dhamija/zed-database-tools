#!/usr/bin/env bash
# Starts a throwaway Oracle Database Free for the integration tests, listening
# on this machine only, with an ordinary user `zdb` (password: zdbtest).
# Prints the variables the tests need. The first start takes a few minutes.
#
#   eval "$(scripts/test-oracle.sh)" && cargo test
#
# The tests also need Oracle Instant Client: see docs/oracle.md.
# Remove it afterwards with: docker rm -f zdb-test-oracle
set -euo pipefail

name=zdb-test-oracle
image=${ZDB_TEST_ORACLE_IMAGE:-container-registry.oracle.com/database/free:latest-lite}
port=${ZDB_TEST_ORACLE_PORT:-55521}

docker rm -f "$name" >/dev/null 2>&1 || true
docker run -d --name "$name" -p "127.0.0.1:$port:1521" -e ORACLE_PWD=Zdbtest_1 "$image" >/dev/null

ready=
for _ in $(seq 1 300); do
  if docker logs "$name" 2>&1 | grep -q 'DATABASE IS READY TO USE'; then
    ready=yes
    break
  fi
  sleep 2
done
if [ -z "$ready" ]; then
  echo "Oracle did not become ready" >&2
  docker logs --tail 30 "$name" >&2
  exit 1
fi

docker exec -i "$name" sqlplus -s -L system/Zdbtest_1@//localhost:1521/FREEPDB1 >&2 <<'SQL'
WHENEVER SQLERROR EXIT FAILURE
CREATE USER zdb IDENTIFIED BY "zdbtest";
GRANT UNLIMITED TABLESPACE TO zdb;
GRANT CREATE SESSION, CREATE TABLE, CREATE VIEW, CREATE SEQUENCE, CREATE PROCEDURE,
      CREATE TRIGGER, CREATE SYNONYM, CREATE TYPE, CREATE MATERIALIZED VIEW TO zdb;
EXIT
SQL

echo "export ZDB_TEST_ORACLE_PORT=$port"
