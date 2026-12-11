#!/bin/sh
set -eu

mkdir -p /data
chown -R 65532:65532 /data

exec su-exec 65532:65532 /usr/bin/elemental-api
