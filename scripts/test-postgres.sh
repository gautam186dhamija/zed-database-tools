#!/usr/bin/env bash
# Starts a throwaway PostgreSQL with TLS for the integration tests, listening on
# this machine only. Prints the variables the tests need.
#
#   eval "$(scripts/test-postgres.sh)" && cargo test
#
# Remove it afterwards with: docker rm -f zdb-test-pg
set -euo pipefail

name=zdb-test-pg
image=${ZDB_TEST_PG_IMAGE:-postgres:17-alpine}
port=${ZDB_TEST_PG_PORT:-55432}
certs=$(cd "$(dirname "$0")/.." && pwd)/target/test-certs

mkdir -p "$certs"
(
  cd "$certs"
  openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=zed-db test CA" \
    -addext "basicConstraints=critical,CA:TRUE" -keyout ca.key -out ca.pem 2>/dev/null
  openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" \
    -keyout server.key -out server.csr 2>/dev/null
  printf 'subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n' >server.ext
  openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 2 \
    -extfile server.ext -out server.pem 2>/dev/null
)

docker rm -f "$name" >/dev/null 2>&1 || true
docker run -d --name "$name" -p "127.0.0.1:$port:5432" \
  -e POSTGRES_PASSWORD=zdbtest -e POSTGRES_DB=zdbtest "$image" >/dev/null

# The first start runs a temporary server without TCP, so wait on TCP.
wait_ready() {
  for _ in $(seq 1 60); do
    docker exec "$name" pg_isready -h 127.0.0.1 -U postgres -q && return 0
    sleep 1
  done
  echo "PostgreSQL did not become ready" >&2
  return 1
}
wait_ready

for file in server.pem server.key; do
  docker exec -i "$name" sh -c "cat > /var/lib/postgresql/data/$file" <"$certs/$file"
done
docker exec "$name" sh -c 'cd /var/lib/postgresql/data && chown postgres server.pem server.key && chmod 600 server.key'
for setting in "ssl_cert_file = 'server.pem'" "ssl_key_file = 'server.key'" "ssl = on"; do
  docker exec "$name" psql -h 127.0.0.1 -U postgres -qc "ALTER SYSTEM SET $setting" >/dev/null
done
docker exec "$name" psql -h 127.0.0.1 -U postgres -qc "SELECT pg_reload_conf()" >/dev/null

echo "export ZDB_TEST_PG_PORT=$port"
echo "export ZDB_TEST_PG_CA=$certs/ca.pem"
