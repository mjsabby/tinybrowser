#!/bin/sh
# Records what Node.js prints for every case; the engine has to print the same.
# Cases run in strict mode, and dates_intl.js in New York.
cd "$(dirname "$0")" || exit 1
for f in ${*:-*.js}; do
    [ "$f" = engine.js ] && continue
    case $f in dates_*) zone=America/New_York ;; *) zone=UTC ;; esac
    { printf '"use strict"; '; cat "$f"; } >".strict.cjs"
    TZ=$zone node .strict.cjs >"${f%.js}.out" 2>&1 || echo "$f failed"
done
rm -f .strict.cjs
