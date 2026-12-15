#!/bin/sh
# The container image's entrypoint. Serving, it listens on every address: on
# 127.0.0.1 alone a published port would reach nothing. A command (add-user,
# backup and the rest) goes to the server as it is.
set -e
server=/opt/haruspex-server/haruspex-server
case "${1:-}" in
"" | -*) exec "$server" --bind-all "$@" ;;
*) exec "$server" "$@" ;;
esac
