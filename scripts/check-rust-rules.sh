#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CRATES_DIR="$ROOT_DIR/crates"

if [[ ! -d "$CRATES_DIR" ]]; then
  echo "crates/ directory not found at $CRATES_DIR" >&2
  exit 1
fi

violations=0

# Strip // line comments before checking so doc/explanatory comments do not trigger false positives.
check_pattern() {
  local label="$1"
  local pattern="$2"
  while IFS= read -r file; do
    if grep -n -E '^[[:space:]]*//' "$file" >/dev/null 2>&1; then
      matches=$(awk '{ sub(/\/\/.*$/, ""); print NR ":" $0 }' "$file" | grep -E "$pattern" || true)
    else
      matches=$(grep -n -E "$pattern" "$file" || true)
    fi
    if [[ -n "$matches" ]]; then
      echo "ERROR [$label] in $file:" >&2
      echo "$matches" >&2
      violations=$((violations + 1))
    fi
  done < <(find "$CRATES_DIR" -type f -name '*.rs' | sort)
}

check_pattern "forbidden #[async_trait]" '#\[[[:space:]]*async_trait'
check_pattern "forbidden dyn Trait" '(^|[^[:alnum:]_])dyn[[:space:]]+[A-Za-z_(]'
check_pattern "forbidden SmolStr::new_inline" 'SmolStr::new_inline'

if [[ "$violations" -gt 0 ]]; then
  echo "Found $violations Rust rule violation(s)." >&2
  exit 1
fi

echo "check-rust-rules.sh: OK (no #[async_trait], dyn Trait, or SmolStr::new_inline found in crates/)"
