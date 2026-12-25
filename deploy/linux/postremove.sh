#!/bin/sh
set -eu

# Retain the data directory, service account and group, even on purge.
if [ -d /run/systemd/system ] && command -v systemctl >/dev/null; then
    systemctl daemon-reload
fi
