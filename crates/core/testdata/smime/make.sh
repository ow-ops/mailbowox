#!/bin/sh
# Writes the S/MIME fixtures: a test authority, Bob's, Carol's and Ada's identities, and mail Ada sent Bob. Needs OpenSSL 3.4 or later.
# Every run makes new keys, so the fixtures change together.
set -eu
out=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

cat >ext.cnf <<'EOF'
[leaf]
basicConstraints=critical,CA:false
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=emailProtection
subjectAltName=email:${ENV::EMAIL}
subjectKeyIdentifier=hash
authorityKeyIdentifier=keyid
[sub]
basicConstraints=critical,CA:true,pathlen:0
keyUsage=critical,keyCertSign,cRLSign
subjectKeyIdentifier=hash
authorityKeyIdentifier=keyid
[signing]
basicConstraints=critical,CA:false
keyUsage=critical,digitalSignature
extendedKeyUsage=emailProtection
subjectAltName=email:${ENV::EMAIL}
[server]
basicConstraints=critical,CA:false
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=serverAuth
subjectAltName=email:${ENV::EMAIL}
EOF

openssl req -x509 -new -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 36500 -subj "/CN=Test Mail CA" \
  -addext "basicConstraints=critical,CA:true" -addext "keyUsage=critical,keyCertSign,cRLSign"

# name, address, extensions, then any dates for openssl x509; issued by $ISSUER, the authority otherwise.
leaf() {
  openssl req -new -newkey rsa:2048 -nodes -keyout "$1.key" -out "$1.csr" -subj "/CN=$1"
  EMAIL=$2 openssl x509 -req -in "$1.csr" -CA "${ISSUER:-ca}.pem" -CAkey "${ISSUER:-ca}.key" -out "$1.pem" \
    -extfile ext.cnf -extensions "$3" "${4:---days}" "${5:-36500}" ${6:+"$6"} ${7:+"$7"}
}
leaf Sub "" sub
leaf Bob bob@example.org leaf
leaf Carol carol@example.org leaf
# Through an intermediate authority, which her mail carries.
ISSUER=Sub leaf Ada ada@example.org leaf
cat ca.pem Sub.pem >chain.pem
leaf Server ada@example.org server
leaf Expired ada@example.org leaf -not_before 20200101000000Z -not_after 20210101000000Z
# For signing only: mail can't be encrypted to it.
leaf Signing ada@example.org signing
openssl req -x509 -new -newkey rsa:2048 -nodes -keyout Mallory.key -out Mallory.pem -days 36500 -subj "/CN=Ada" \
  -addext "subjectAltName=email:ada@example.org" -addext "extendedKeyUsage=emailProtection"

openssl pkcs12 -export -inkey Bob.key -in Bob.pem -certfile ca.pem -name Bob -passout pass:bob-password -out "$out/bob.p12"
openssl pkcs12 -export -inkey Bob.key -in Bob.pem -certfile ca.pem -name Bob -passout pass:bob-password \
  -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 -out "$out/bob-legacy.p12"
cat Bob.key Bob.pem ca.pem >"$out/bob.pem"
cat Carol.key Carol.pem >"$out/carol.pem"
cp ca.pem "$out/ca.pem"
cp Ada.pem "$out/ada.pem"
cat Ada.key Ada.pem Sub.pem >"$out/ada-identity.pem"
cp Expired.pem "$out/expired.pem"
cat Expired.key Expired.pem >"$out/expired-identity.pem"
cp Signing.pem "$out/signing.pem"
cp Mallory.pem "$out/mallory.pem"

headers() {
  printf 'From: Ada <ada@example.org>\r\nTo: Bob <bob@example.org>\r\nSubject: %s\r\nDate: Mon, 1 Jun 2026 09:00:00 +0000\r\n' "$1"
}

printf 'Content-Type: text/plain; charset=utf-8\r\n\r\nSigned, not sealed.\r\n' >plain.mime
printf 'Content-Type: text/html; charset=utf-8\r\n\r\n<p>Sealed.</p><img src="https://tracker.example/pixel.png">\r\n' >html.mime

# name, which is its subject too, then the openssl cms arguments.
mail() {
  name=$1
  shift
  { headers "$name"; openssl cms "$@" -crlfeol; } >"$out/$name.eml"
}
sign() { echo -sign -signer "$1.pem" -inkey "$1.key" -md sha256 -certfile chain.pem; }
mail signed -in plain.mime $(sign Ada) -outform SMIME -binary
mail opaque-signed -in plain.mime $(sign Ada) -outform SMIME -binary -nodetach -stream -keyid
mail sha1-signed -in plain.mime -sign -signer Ada.pem -inkey Ada.key -md sha1 -outform SMIME -binary
mail self-signed -in plain.mime $(sign Mallory) -outform SMIME -binary
mail server-signed -in plain.mime $(sign Server) -outform SMIME -binary
mail expired-signed -in plain.mime $(sign Expired) -outform SMIME -binary
mail encrypted -in html.mime -encrypt -aes-256-cbc -recip Ada.pem -recip Bob.pem -outform SMIME -stream
mail encrypted-3des -in plain.mime -encrypt -des3 -recip Bob.pem -keyopt rsa_padding_mode:oaep -keyid -outform SMIME
openssl cms -in html.mime $(sign Ada) -outform SMIME -binary -crlfeol >signed.mime
mail encrypted-signed -in signed.mime -encrypt -aes-128-gcm -recip Bob.pem -keyopt rsa_padding_mode:oaep \
  -keyopt rsa_oaep_md:sha256 -keyopt rsa_mgf1_md:sha256 -outform SMIME
