#!/bin/sh
# Visitors behind a trusted proxy are told apart, and nobody else can pretend to be one.
# Needs the running stack of the browser tests, with ClickHouse's password "test".
set -eu

app=http://localhost:18090
agent='Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36'
key=$(docker compose run --rm ryvr ryvr:site-add proxy.example | grep -o 'ryvr_ingest_[A-Za-z0-9_]*' | head -n 1)

# Two visitors open a page through a proxy. Prints how many people that was.
visitors() {
    for ip in 203.0.113.1 203.0.113.2; do
        curl -sf -o /dev/null "$app/e" -H "X-Forwarded-For: $ip" -H "User-Agent: $agent" \
            -d "{\"k\":\"$key\",\"u\":\"https://proxy.example/$1\"}"
    done
    for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do
        found=$(docker compose exec -T clickhouse clickhouse-client --user ryvr --password test --format CSV \
            --query "SELECT count(), uniq(visitor_id) FROM ryvr.events WHERE pathname = '/$1'")
        case "$found" in
            2,*) break ;;
        esac
        sleep 1
    done
    echo "$found"
}

expect() {
    echo "$1: hits, visitors = $2 (expected $3)"
    [ "$2" = "$3" ]
}

expect untrusted "$(visitors untrusted)" 2,1

# The host reaches Caddy through the network's gateway.
echo 'RYVR_TRUSTED_PROXIES=172.31.77.1' >>.env
docker compose up -d
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do
    curl -sf "$app/health" && break
    sleep 1
done

expect trusted "$(visitors trusted)" 2,2
