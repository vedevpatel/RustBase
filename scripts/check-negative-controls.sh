#!/usr/bin/env bash
# Compile-time negative controls (P2.1d): building with each
# `negative-control-*` feature must fail, with exactly the errors that keep
# a display preview from becoming a key or a value
# (src/postgres/negative_controls.rs). A build that succeeds, or fails for
# any other reason, fails this check.
set -euo pipefail
cd "$(dirname "$0")/.."

# feature, then the error codes it must produce
check() {
    local feature=$1
    shift
    local output
    output=$(cargo check --locked --color never --message-format short --features "$feature" 2>&1) && {
        echo "$feature compiled: a preview can become a key or a value." >&2
        exit 1
    }
    local status=0 code others
    for code in "$@"; do
        if ! grep -q "negative_controls.rs.*error\[$code\]" <<<"$output"; then
            echo "$feature: missing the expected compile error $code." >&2
            status=1
        fi
    done
    others=$(grep 'error\[' <<<"$output" | grep -v 'negative_controls.rs' || true)
    if [[ -n "$others" ]]; then
        echo "$feature: unexpected compile errors:" >&2
        echo "$others" >&2
        status=1
    fi
    if [[ $status -ne 0 ]]; then
        echo "$output" >&2
        exit 1
    fi
    echo "$feature fails to compile, as required ($*)."
}

check negative-control-preview-as-key E0308 E0624
check negative-control-key-from-parts E0451
