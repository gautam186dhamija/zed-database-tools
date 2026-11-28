#!/usr/bin/env bash
# A throwaway SSH server that can reach the test database, for tunnel tests.
# Run scripts/test-postgres.sh first. Publishes only on 127.0.0.1.
# Prints the environment the tests need.
set -euo pipefail

port=${ZDB_TEST_SSH_PORT:-55422}
database=zdb-test-pg
name=zdb-test-ssh
network=zdb-test-net
directory=$(cd "$(dirname "$0")/.." && pwd)/target/test-ssh
mkdir -p "$directory"
chmod 700 "$directory"
rm -f "$directory"/key* "$directory"/other* "$directory"/known_hosts "$directory"/changed_hosts
ssh-keygen -q -t ed25519 -N '' -f "$directory/key"

docker network inspect "$network" >/dev/null 2>&1 || docker network create "$network" >/dev/null
# Fails harmlessly when already connected.
docker network connect "$network" "$database" 2>/dev/null || true
docker rm -f "$name" >/dev/null 2>&1 || true
docker run -d --name "$name" --network "$network" -p "127.0.0.1:$port:22" alpine:3 sh -c '
  apk add -q openssh-server &&
  adduser -D tunnel && sed -i "s/^tunnel:!/tunnel:*/" /etc/shadow &&
  ssh-keygen -q -A &&
  exec /usr/sbin/sshd -D -e -o PasswordAuthentication=no -o AllowTcpForwarding=yes
' >/dev/null

for _ in $(seq 60); do
  docker exec "$name" pgrep -x sshd >/dev/null 2>&1 && break
  sleep 1
done
docker exec -i "$name" sh -c '
  mkdir -p /home/tunnel/.ssh && cat > /home/tunnel/.ssh/authorized_keys &&
  chown -R tunnel /home/tunnel/.ssh && chmod 700 /home/tunnel/.ssh
' < "$directory/key.pub"
# The host key comes from inside the container, not over the network.
printf '[127.0.0.1]:%s %s\n' "$port" \
  "$(docker exec "$name" cut -d' ' -f1,2 /etc/ssh/ssh_host_ed25519_key.pub)" > "$directory/known_hosts"

# A different key, as if the server had been replaced.
ssh-keygen -q -t ed25519 -N '' -f "$directory/other"
printf '[127.0.0.1]:%s %s\n' "$port" "$(cut -d' ' -f1,2 "$directory/other.pub")" > "$directory/changed_hosts"

cat > "$directory/config" <<CONFIG
Host zdb-test-bastion zdb-test-unknown zdb-test-changed
  HostName 127.0.0.1
  Port $port
  User tunnel
  IdentityFile "$directory/key"
  IdentitiesOnly yes
  IdentityAgent none
  GlobalKnownHostsFile /dev/null
Host zdb-test-bastion
  UserKnownHostsFile "$directory/known_hosts"
Host zdb-test-unknown
  UserKnownHostsFile /dev/null
Host zdb-test-changed
  UserKnownHostsFile "$directory/changed_hosts"
CONFIG
# Used instead of `ssh`, so the tests never read the user's SSH settings.
printf '#!/bin/sh\nexec ssh -F "%s" "$@"\n' "$directory/config" > "$directory/ssh"
chmod 700 "$directory/ssh"

for _ in $(seq 30); do
  if "$directory/ssh" -o BatchMode=yes zdb-test-bastion true 2>/dev/null; then
    echo "export ZDB_TEST_SSH=$directory/ssh"
    exit 0
  fi
  sleep 1
done
echo "the SSH test server did not become ready" >&2
docker logs "$name" >&2
exit 1
