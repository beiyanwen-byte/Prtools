#!/usr/bin/env bash
# Offline loopback TLS fixtures only. No changes to system trust or existing keys.
set -euo pipefail
umask 077
cd "$(dirname "$0")/../crates/prtools-github/tests"
if [[ -e fixtures || -L fixtures ]]; then
  for f in server.key ca{1,2,3}.pem server-ca{1,2,3}.pem; do
    [[ -s fixtures/$f ]] || { echo 'Incomplete fixtures; preserve or move the directory before retrying.' >&2; exit 1; }
  done
  exit 0
fi
tmp=$(mktemp -d "${TMPDIR:-/tmp}/prtools-tls.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/fixtures"
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -noenc \
  -subj '/O=Prtools Synthetic Test/CN=localhost' -keyout "$tmp/fixtures/server.key" -out "$tmp/server.csr"
printf '%s\n' 'basicConstraints=critical,CA:FALSE' 'extendedKeyUsage=serverAuth' \
  'subjectAltName=IP:127.0.0.1,DNS:localhost' > "$tmp/extensions"
for id in 1 2 3; do
  ca="$tmp/fixtures/ca$id.pem"
  openssl req -new -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -noenc \
    -subj "/O=Prtools Synthetic Test/CN=Test CA $id" -days 3650 \
    -addext 'basicConstraints=critical,CA:TRUE' -addext 'keyUsage=critical,keyCertSign,cRLSign' \
    -keyout "$tmp/ca$id.key" -out "$ca"
  openssl x509 -req -in "$tmp/server.csr" -CA "$ca" -CAkey "$tmp/ca$id.key" \
    -set_serial "$id" -days 3650 -extfile "$tmp/extensions" -out "$tmp/fixtures/server-ca$id.pem"
done
mv -T "$tmp/fixtures" fixtures
