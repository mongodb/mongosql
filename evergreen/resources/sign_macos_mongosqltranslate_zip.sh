#!/bin/bash
# Uses macnotary to sign and notarize the mac dynamic library `libmongosqltranslate.dylib`.
# The key id and secret were set as MACOS_NOTARY_KEY and MACOS_NOTARY_SECRET
# env vars from the expansions. The macnotary client will look for these env
# vars so we don't need to pass the credentials as CLI options.

# Turn on verbose debugging for remainder of script
set -o xtrace
set -o errexit
set -o verbose

# Turn the executable into a zip
zip -r libmongosqltranslate.zip libmongosqltranslate.dylib
rm libmongosqltranslate.dylib

MACNOTARY_VERSION=v3.11.2
# Notary service URL: Evergreen expansion macos_notary_url if set, otherwise the default.
MACOS_NOTARY_URL="${macos_notary_url:-https://dev.macos-notary.build.10gen.cc/api}"

curl -LO "https://macos-notary-1628249594.s3.amazonaws.com/releases/client/${MACNOTARY_VERSION}/darwin_amd64.zip"
unzip darwin_amd64.zip
chmod 0755 ./darwin_amd64/macnotary

./darwin_amd64/macnotary -v

./darwin_amd64/macnotary \
    --task-comment "Signing libmongosqltranslate.dylib" \
    --file "$PWD/libmongosqltranslate.zip" \
    --mode notarizeAndSign \
    --url "$MACOS_NOTARY_URL" \
    --bundleId com.mongodb.mongosql \
    --out-path "$PWD/libmongosqltranslate-signed.zip"

unzip libmongosqltranslate-signed.zip
if [ ! -f "libmongosqltranslate.dylib" ]; then
    echo "Error: libmongosqltranslate.dylib does not exist."
    exit 1
fi
