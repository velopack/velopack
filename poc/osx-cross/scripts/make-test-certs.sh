#!/bin/bash
# Creates throwaway "Developer ID" look-alike certificates for tests. Usage: make-test-certs.sh <outdir>
set -euo pipefail
mkdir -p "$1"; cd "$1"; umask 077
openssl req -x509 -newkey rsa:2048 -nodes -days 7 -keyout ca.key -out ca.pem -subj "/CN=osx-cross test root" \
  -addext "basicConstraints=critical,CA:true" -addext "keyUsage=critical,keyCertSign" 2>/dev/null
printf 'test' > password.txt
leaf() { # file, name, extended key usage
  openssl req -newkey rsa:2048 -nodes -keyout "$1.key" -out "$1.csr" -subj "/UID=TESTTEAM01/CN=$2: Test (TESTTEAM01)/OU=TESTTEAM01/O=Test/C=US" 2>/dev/null
  printf 'basicConstraints=critical,CA:false\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=critical,%s\n' "$3" > "$1.ext"
  openssl x509 -req -in "$1.csr" -CA ca.pem -CAkey ca.key -CAcreateserial -days 7 -extfile "$1.ext" -out "$1.pem" 2>/dev/null
  openssl pkcs12 -export -legacy -inkey "$1.key" -in "$1.pem" -out "$1.p12" -passout file:password.txt
  openssl pkcs12 -export -legacy -inkey "$1.key" -in "$1.pem" -certfile ca.pem -out "$1-chain.p12" -passout file:password.txt
}
leaf app "Developer ID Application" codeSigning
leaf installer "Developer ID Installer" 1.2.840.113635.100.4.13
