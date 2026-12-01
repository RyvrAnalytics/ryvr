set -e
# The tables are brought up to date first, whatever runs next.
ryvr migrate --force >/dev/null
exec ryvr "$@"
