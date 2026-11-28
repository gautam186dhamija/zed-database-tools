#!/usr/bin/env bash
# Starts a throwaway MySQL or MariaDB with TLS for the integration tests,
# listening on this machine only. Prints the variables the tests need.
#
#   eval "$(scripts/test-mysql.sh)" && cargo test
#   ZDB_TEST_MYSQL_IMAGE=mariadb:11 scripts/test-mysql.sh
#
# Remove it afterwards with: docker rm -f zdb-test-mysql
set -euo pipefail

name=zdb-test-mysql
image=${ZDB_TEST_MYSQL_IMAGE:-mysql:8.4}
port=${ZDB_TEST_MYSQL_PORT:-55306}
certs=$(cd "$(dirname "$0")/.." && pwd)/target/test-certs-mysql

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
  # Read by the server's own user inside the container. These keys are
  # thrown away with it.
  chmod 644 ca.pem server.pem server.key
)

docker rm -f "$name" >/dev/null 2>&1 || true
docker create --name "$name" -p "127.0.0.1:$port:3306" \
  -e MYSQL_ROOT_PASSWORD=zdbtest -e MYSQL_DATABASE=zdbtest "$image" \
  --ssl-ca=/etc/zdb-ca.pem --ssl-cert=/etc/zdb-server.pem --ssl-key=/etc/zdb-server.key >/dev/null
for file in ca.pem server.pem server.key; do
  docker cp -q "$certs/$file" "$name:/etc/zdb-$file"
done
docker start "$name" >/dev/null

# The first start runs a temporary server without TCP, so wait on TCP.
client='client=$(command -v mysql || command -v mariadb); exec "$client" -h 127.0.0.1 -uroot -pzdbtest -e "SELECT 1"'
for _ in $(seq 1 90); do
  if docker exec "$name" sh -c "$client" >/dev/null 2>&1; then
    echo "export ZDB_TEST_MYSQL_PORT=$port"
    echo "export ZDB_TEST_MYSQL_CA=$certs/ca.pem"
    exit 0
  fi
  sleep 1
done
echo "MySQL did not become ready" >&2
docker logs --tail 20 "$name" >&2
exit 1
