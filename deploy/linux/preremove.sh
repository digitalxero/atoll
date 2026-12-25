#!/bin/sh
set -eu

# dpkg passes "remove" and RPM passes zero on final removal. Leave rolling
# restarts to the operator when replacing a running cluster member.
case "$1" in
    remove|0)
        if [ -d /run/systemd/system ] && command -v systemctl >/dev/null; then
            systemctl stop atoll.service
            systemctl disable atoll.service
        fi
        ;;
esac
