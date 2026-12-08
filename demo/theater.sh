#!/usr/bin/env bash
# DataCastle Heralds — a terminal theater show walking through the demo.
#
#   AUTO=1   advance scenes automatically instead of waiting for a key
#   SPEED=0  print instantly (no typewriter effect); default 0.012 s/char
#   BIN=...  path to the datacastle-heralds binary
set -euo pipefail

cd "$(dirname "$0")/.."

BIN=${BIN:-target/debug/datacastle-heralds}
AUTO=${AUTO:-0}
SPEED=${SPEED:-0.012}
TASK=demo/tasks/fhir2pdf
DATA=demo/data
OUT=demo/output/theater

# Without a terminal there is no one to press keys: run straight through.
if [[ ! -t 0 || ! -t 1 ]]; then AUTO=1; SPEED=0; fi

if [[ -t 1 ]]; then
  B=$'\e[1m' DIM=$'\e[2m' IT=$'\e[3m' R=$'\e[0m'
  GOLD=$'\e[38;5;178m' RED=$'\e[38;5;167m' CYAN=$'\e[38;5;80m' GREEN=$'\e[38;5;114m' GREY=$'\e[38;5;245m'
else
  B= DIM= IT= R= GOLD= RED= CYAN= GREEN= GREY=
fi
COLS=$(tput cols 2>/dev/null || echo 80); (( COLS > 100 )) && COLS=100; COLS=$(( COLS - 4 ))

BAT=$(command -v batcat || command -v bat || true)

# --- stagecraft ------------------------------------------------------------

rule()  { local line; printf -v line '%*s' "$COLS" ''; printf '  %s%s%s\n' "$GREY" "${line// /─}" "$R"; }

typeout() {  # typewriter print of $1
  if [[ $SPEED == 0 ]]; then printf '%s' "$1"; return; fi
  local s=$1 i
  for (( i = 0; i < ${#s}; i++ )); do printf '%s' "${s:i:1}"; sleep "$SPEED"; done
}

# The narrator speaks (italic, indented).
narrate() { printf '  %s%s' "$IT" "$GOLD"; typeout "$*"; printf '%s\n' "$R"; }

# A stage direction.
direction() { printf '  %s[%s]%s\n' "$DIM" "$*" "$R"; }

pause() {
  if [[ $AUTO == 1 ]]; then sleep "${1:-1.5}"; return; fi
  printf '\n  %s▶ press any key%s' "$GREY" "$R"
  read -rsn1 _ </dev/tty
  printf '\r\e[K'
}

act() {  # act <numeral> <title>
  [[ -t 1 ]] && clear
  printf '\n  %s%s%s%s  %s%s%s\n' "$B" "$RED" "${1:+ACT $1}" "$R" "$B" "$2" "$R"
  rule; echo
}

show_file() {  # show_file <path> [line-range for bat, e.g. 1:20]
  printf '  %s📜 %s%s\n' "$CYAN" "$1" "$R"
  if [[ -n $BAT ]]; then
    "$BAT" --paging=never --style=numbers,grid --color=always ${2:+--line-range "$2"} "$1" | sed 's/^/  /'
  else
    if [[ -n ${2:-} ]]; then sed -n "${2%:*},${2#*:}p" "$1"; else cat "$1"; fi | sed 's/^/    /'
  fi
}

# Run a command on stage, showing it first.
perform() {
  printf '  %s$%s %s%s%s\n' "$GREEN" "$R" "$B" "$*" "$R"
  "$@" 2>&1 | sed "s/^/    ${GREY}│${R} /"
}

# --- the show --------------------------------------------------------------

[[ -t 1 ]] && clear
cat <<EOF

${GOLD}${B}
        |>>>                                        |>>>
        |                    ${RED}DataCastle${GOLD}                 |
    _  _|_  _           ${RED}~ H E R A L D S ~${GOLD}         _  _|_  _
   |;|_|;|_|;|                                    |;|_|;|_|;|
   \\.    .  /       ${R}${IT}a tale of tasks, containers${GOLD}${B}    \\.    .  /
    \\:  .  /             ${R}${IT}and data kept safe${GOLD}${B}          \\:  .  /
     ||:   |                                        ||:   |
     ||:.  |                                        ||:.  |
  ___||_:__|________________________________________||_:__|___
${R}
EOF
narrate "In the castle, the data never leaves the walls."
narrate "Instead, heralds carry the work inside: small, sealed tasks."
narrate "Tonight we follow one of them — fhir2pdf — from scroll to result."
pause

# ---------------------------------------------------------------------------
act I "The Scroll — a task is a folder"
narrate "Every task travels as a folder. Here is ours:"
echo
if command -v tree >/dev/null; then tree -C "$TASK" | sed 's/^/    /'; else ls -1 "$TASK" | sed 's/^/    /'; fi
echo
narrate "At its heart lies TASK-DEFINITION.yaml — the herald's scroll."
pause 1
echo
show_file "$TASK/TASK-DEFINITION.yaml"
echo
narrate "tasks: run in order, one step each. Every task's id names the dataset it produces."
narrate "GatherData brings data in; ExecInContainer works on it; UploadData sends results out."
narrate "Here: gather local patient bundles, then render them in a container."
pause

# ---------------------------------------------------------------------------
act II "The Herald learns to read"
narrate "The Rust side parses the scroll into an ExecutionTaskDefinition."
narrate "Unknown keys are refused, and every input must name an earlier task —"
narrate "a forged scroll is turned away at the gate."
echo
show_file src/datamodel.rs 20:32
pause

# ---------------------------------------------------------------------------
act III "The Costume — what runs inside"
narrate "An ExecInContainer task may name a build folder with a Containerfile."
narrate "If it does, the herald builds it and tags it with the oci_image name."
echo
show_file "$TASK/Containerfile"
echo
narrate "The program inside reads /data/input and writes /data/output. That is all it knows."
echo
show_file "$TASK/fhir2pdf.py" 73:88
pause

# ---------------------------------------------------------------------------
act IV "The Treasury — finding the data"
narrate "A local GatherData source is resolved inside the data root:"
echo
printf '    %s<data-root>/<data_source>/<version>/<data_path>%s\n' "$CYAN" "$R"
printf '    %s%s/fhir-demo/v1/patients%s\n\n' "$B" "$DATA" "$R"
narrate "Paths that try to escape the data root are rejected."
narrate "Here is what lies in the treasury — synthetic FHIR bundles:"
echo
for f in "$DATA"/fhir-demo/v1/patients/*.json; do
  if command -v jq >/dev/null; then
    jq -r --arg f "$(basename "$f")" '
      [.entry[].resource] as $r
      | ($r[] | select(.resourceType == "Patient") | .name[0] | "\(.given | join(" ")) \(.family)") as $n
      | "    📁 \($f)  →  \($n)  (\($r | map(.resourceType) | group_by(.) | map("\(length)× \(.[0])") | join(", ")))"' "$f"
  else
    printf '    📁 %s\n' "$(basename "$f")"
  fi
done
pause

# ---------------------------------------------------------------------------
act V "The Performance"
narrate "Now the herald does its work, step by step. Watch the podman commands closely:"
narrate "input datasets are mounted read-only, and the container gets --network=none."
pause 1
echo
rm -rf "$OUT"
perform "$BIN" run "$TASK" --data-root "$DATA" --output "$OUT"
echo
narrate "The container is gone (--rm). Only its output remains."
pause

# ---------------------------------------------------------------------------
act VI "The Reviews"
narrate "What came out of the castle:"
echo
ls -l "$OUT"/pdfs | tail -n +2 | sed 's/^/    /'
echo
if command -v pdftotext >/dev/null; then
  for pdf in "$OUT"/pdfs/*.pdf; do
    printf '  %s📄 %s%s\n' "$CYAN" "$(basename "$pdf")" "$R"
    pdftotext -layout "$pdf" - | grep -v '^\s*$' | sed "s/^/    ${GREY}│${R} /"
    echo
  done
fi
pause

# ---------------------------------------------------------------------------
act "" "Curtain Call"
cat <<EOF
  ${B}What we saw${R}

    ${GOLD}1.${R} A task is a folder: ${CYAN}TASK-DEFINITION.yaml${R} (+ container build folders)
    ${GOLD}2.${R} The herald parses it strictly into an ${CYAN}ExecutionTaskDefinition${R}: a list of tasks
    ${GOLD}3.${R} ${CYAN}GatherData${R} brings data in, ${CYAN}ExecInContainer${R} computes, ${CYAN}UploadData${R} sends out
    ${GOLD}4.${R} Datasets are mounted ${B}read-only${R}; containers run with ${B}no network${R}
    ${GOLD}5.${R} Only the herald itself talks to the outside world — visibly, step by step

  ${B}Not yet on the playbill${R}

    ${GREY}· InputDataSet and OutputDataDefinition are still empty
    · tasks run one after another; no distribution across sites yet
    · no signing or approval of task definitions${R}

  ${GOLD}${IT}Run it again without the show:  make run-demo${R}
  ${GOLD}${IT}The bigger play (FHIR → statistics → report → upload):  make services serve${R}

EOF
