#!/bin/sh
# Non-destructive integration checks. Run on a real IBM i PASE partition.
# Optional first argument selects the executable to test. Fail fast on
# unexpected command errors or mismatched output.
set -eu
BIN=${1:-./target/release/db2util-rs}
"$BIN" -v
# Regression: normal query must not pass a 16 MiB buffer to SQLGetData.
"$BIN" --max-rows 1 "select * from QIWS.QCUSTCDT"
# Verify a multichunk text value exactly; run after confirming short queries.
long=$("$BIN" -o csv "values cast(repeat('x', 9000) as varchar(9000))")
expected=$(awk 'BEGIN {printf "\042"; for (i=0;i<9000;i++) printf "x"; printf "\042"}')
[ "$long" = "$expected" ] || { echo "Long character retrieval mismatch" >&2; exit 1; }
# Exercise naming, JSON container shapes and character parameter binding.
"$BIN" --sql-naming -o json "select CURRENT_USER as PROFILE from SYSIBM.SYSDUMMY1"
"$BIN" -o json --json-container array "select CURRENT_USER as PROFILE, CURRENT_DATE as TODAY from SYSIBM.SYSDUMMY1"
"$BIN" -p "Jones" -o json "select cast(? as varchar(20)) as NAME from SYSIBM.SYSDUMMY1"
# Assert a bound SQL NULL remains a JSON null (not an empty string).
out=$("$BIN" --param-null -o json "select cast(? as varchar(20)) as N from SYSIBM.SYSDUMMY1")
printf '%s\n' "$out" | grep -F '"N":null' >/dev/null
printf '%s\n' "$out"
"$BIN" -o json "select decimal(-0.25,10,2) as AMOUNT, cast(null as int) as N from SYSIBM.SYSDUMMY1"
"$BIN" -o json "select 'a,b' as A, 'a''b' as B from SYSIBM.SYSDUMMY1 where 1=0"
# Verify the JSON representation of large integers, DECFLOAT and binary.
out=$("$BIN" -o json "select bigint(1234567890123) as BIG, decfloat(-0.25) as DF from SYSIBM.SYSDUMMY1")
printf '%s\n' "$out" | grep -F '"BIG":1234567890123' >/dev/null
printf '%s\n' "$out"
out=$("$BIN" -o json "select cast(BX'00FF10' as varbinary(3)) as BIN from SYSIBM.SYSDUMMY1")
printf '%s\n' "$out" | grep -F '"BIN":"00FF10"' >/dev/null
printf '%s\n' "$out"
"$BIN" -o csv --header --max-rows 2 "select * from QIWS/QCUSTCDT"
# Negative cases must fail: missing parameter and nonexistent object.
if "$BIN" "select cast(? as integer) from SYSIBM.SYSDUMMY1" >/dev/null; then
    echo "Expected missing parameter failure" >&2; exit 1
fi
if "$BIN" "select * from SYSIBM.NO_SUCH_TABLE_ABC123" >/dev/null; then
    echo "Expected SQL failure" >&2; exit 1
fi
echo "Native smoke checks completed."
