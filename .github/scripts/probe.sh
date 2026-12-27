#!/usr/bin/env bash
# Temporary: runs the runner tests again and again, and counts the crashes.
# usage: probe.sh <seconds> <parallel> <label> <test flags...>
end=$((SECONDS + $1)); par=$2; label=$3; shift 3
mkdir -p "logs-$label"
one() {
  w=$1; shift
  n=0
  while [ $SECONDS -lt "$end" ]; do
    n=$((n + 1)); log="logs-$label/$w-$n"
    (cd internal/runner && ../../probe.exe "$@") > "$log" 2>&1
    code=$?
    if [ $code = 0 ]; then rm "$log"; else echo "exit $code" >> "$log"; fi
  done
  echo $n > "logs-$label/count-$w"
}
for w in $(seq "$par"); do one "$w" "$@" & done
wait
runs=$(cat logs-"$label"/count-* | awk '{n += $1} END {print n}')
crashes=$(grep -lE '0xc0000005|fatal error|unexpected fault|^exit (5|139|3221225477)$' logs-"$label"/[0-9]* 2>/dev/null | wc -l)
other=$(($(ls logs-"$label"/[0-9]* 2>/dev/null | wc -l) - crashes))
echo "PROBE-RESULT $label: runs $runs, crashes $crashes, other failures $other"
for f in $(grep -lE '0xc0000005|fatal error|unexpected fault' logs-"$label"/[0-9]* 2>/dev/null | head -1); do
  echo "PROBE-TRACE $f"; grep -vE '^\s*$' "$f" | head -14; echo "PROBE-END"
done
for f in $(grep -LE '0xc0000005|fatal error|unexpected fault' logs-"$label"/[0-9]* 2>/dev/null | head -2); do
  echo "PROBE-OTHER $f"; tail -8 "$f"; echo "PROBE-END"
done
exit 0
