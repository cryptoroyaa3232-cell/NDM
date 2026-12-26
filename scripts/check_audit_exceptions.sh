#!/usr/bin/env bash
# Every advisory ignored in .cargo/audit.toml must be explained in docs/DEPENDENCIES.md (and vice versa), so an
# exception cannot be added, or left behind, without a written reason.
set -euo pipefail
cd "$(dirname "$0")/.."
ignored=$(grep -oE '"RUSTSEC-[0-9]{4}-[0-9]{4}"' .cargo/audit.toml | tr -d '"' | sort -u)
documented=$(sed -n '/<!-- exceptions:begin -->/,/<!-- exceptions:end -->/p' docs/DEPENDENCIES.md | grep -oE 'RUSTSEC-[0-9]{4}-[0-9]{4}' | sort -u)
missing=$(comm -23 <(echo "$ignored") <(echo "$documented"))
stale=$(comm -13 <(echo "$ignored") <(echo "$documented"))
status=0
if [ -n "$missing" ]; then echo "Ignored in .cargo/audit.toml but not documented in docs/DEPENDENCIES.md:"; echo "$missing"; status=1; fi
if [ -n "$stale" ]; then echo "Documented as an exception but not ignored in .cargo/audit.toml:"; echo "$stale"; status=1; fi
[ $status -eq 0 ] && echo "audit exceptions and docs agree ($(echo "$ignored" | wc -l) entries)"
exit $status
