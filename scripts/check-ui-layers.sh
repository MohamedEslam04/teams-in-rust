#!/usr/bin/env bash
# Keeps the Slint UI's layers honest (see crates/ironteams/ui/README.md):
#
#  1. A file only imports from its own layer or a lower one:
#       tokens, stores  <-  atoms  <-  molecules  <-  organisms  <-  pages  <-  app.slint
#  2. Colour literals (#rgb, #rgba, #rrggbb, #rrggbbaa) live in ui/tokens/ and nowhere else. Comments
#     are not checked.
#  3. Region colours: the files of an area named in `rule3_areas` read their colours from their
#     `c` input (a `Tokens`), never from the flat colour properties of `Theme` (`Theme.main`,
#     `Theme.fg`, `Theme.dark`, ...), so the nav and the call screen can have colours of their
#     own. Areas: atoms (ui/atoms/ and tokens/motion.slint), molecules, nav (`nav_set`) and call
#     (`call_set`); the other organisms and the pages may read the flat colours. The forbidden
#     names are read from tokens/theme.slint. Non-colour `Theme` properties (`Theme.font-body`,
#     `Theme.radius-card`, ...) stay readable. Comments are not checked.
#  4. Every `Theme.x` and `Fixed.x` read names a property the global declares, so a removed
#     alias (`Theme.sidebar`, `Theme.card`) or a misspelt token fails here, not only in CI.
#  5. Literal ratchet (docs/designs/ui-presets-phase0.md). Outside ui/tokens/ and comments, a
#     literal `Npx` (N > 0) or a weight number used as the value of `border-radius` (radius),
#     `font-size` (text), `font-weight` (weight), `padding`, `padding-*` or `spacing` (pad), or
#     `drop-shadow-blur` or `drop-shadow-offset-*` (elev) is counted per file and kind, at the head
#     and at the merge base (`git merge-base HEAD origin/dev`, or `--base <rev>`). A file whose
#     count of any kind is higher at the head fails. A new file is compared with zero, a renamed
#     file with its old path, a deleted file is ignored, and a count that goes down needs no edit.
#     `0px` and expressions (`self.height / 2`, `Theme.radius-card`) are not counted. The files and
#     folders in ui/token-clean.txt (one path under ui/ per line, `#` starts a comment) must have
#     none at all. A line ending in `// px-ok: <reason>` is not counted (icon drawing geometry, for
#     example); every px-ok is listed with its reason, and one with no reason fails.
#     Two more kinds are counted only in their listed files (`line_files`, `size_files`;
#     docs/designs/ui-presets-release2.md, Technical Plan, section 7): `border-width` (line) and
#     `height`, `width`, `min-height` or `min-width` (size). For them rule 5 is a ratchet only:
#     token-clean keeps meaning the five kinds above, and other files are not counted for them.
#
# Run from anywhere: bash scripts/check-ui-layers.sh [--base <rev>]. Exits 1 and names each offence.
# Without a merge base (a shallow clone) rule 5 says so and, under CI, fails. The other options are
# for scripts/test-check-ui-layers.sh: --literals-only (skip rules 1-4), --ui <dir>,
# --base-ui <dir> (compare with a directory instead of a Git revision), --clean-list <file>,
# --renamed <new>=<old> (repeatable) and --counts (print `<path> r t w p e l s` per file and stop).
set -euo pipefail

base_rev=""
base_ui=""
literals_only=0
counts_only=0
renames=()
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ui="$repo/crates/ironteams/ui"
clean_list=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --base) base_rev=${2:?--base needs a revision}; shift 2 ;;
        --base-ui) base_ui=${2:?--base-ui needs a directory}; shift 2 ;;
        --ui) ui=${2:?--ui needs a directory}; shift 2 ;;
        --clean-list) clean_list=${2:?--clean-list needs a file}; shift 2 ;;
        --renamed) renames+=("${2:?--renamed needs new=old}"); shift 2 ;;
        --literals-only) literals_only=1; shift ;;
        --counts) counts_only=1; literals_only=1; shift ;;
        *)
            echo "usage: bash scripts/check-ui-layers.sh [--base <rev>]" >&2
            exit 2
            ;;
    esac
done
ui="$(cd "$ui" && pwd)"
[ -z "$base_ui" ] || base_ui="$(cd "$base_ui" && pwd)"
[ -n "$clean_list" ] || clean_list="$ui/token-clean.txt"
case "$clean_list" in /*) ;; *) clean_list="$PWD/$clean_list" ;; esac
fail=0

# The areas rule 3 covers (docs/designs/theme-engine.md).
rule3_areas="atoms molecules nav call"
# The nav: the rail, the sidebar and the chat list.
nav_set=(organisms/app_rail.slint organisms/apps_rail.slint organisms/sidebar.slint
    organisms/lists.slint organisms/chat_list_extras.slint organisms/communities_section.slint
    organisms/web_parity.slint)
# The call screen: every component reachable from CallWindow, CallMini, CallIncoming and
# CallOutgoing that is not an atom or a molecule.
call_set=(pages/call_window.slint organisms/call_audio_menu.slint organisms/call_camera_menu.slint
    organisms/call_feedback.slint organisms/call_health.slint organisms/call_incoming.slint organisms/call_keypad.slint organisms/call_mini.slint
    organisms/call_outgoing.slint organisms/call_people.slint organisms/call_prejoin.slint
    organisms/call_stage.slint organisms/desktop_call_window.slint organisms/share_window.slint organisms/call_top_bar.slint organisms/call_transfer.slint
    organisms/video_effects.slint organisms/video_preview.slint)

# The layer of a file (by its path under ui/), as a number: higher may import lower.
rank() {
    case "$1" in
        tokens/*|stores/*) echo 0 ;;
        atoms/*) echo 1 ;;
        molecules/*) echo 2 ;;
        organisms/*) echo 3 ;;
        pages/*) echo 4 ;;
        app.slint) echo 5 ;;
        *) echo -1 ;;
    esac
}

cd "$ui"
mapfile -t files < <(find . -name '*.slint' -not -path './fonts/*' | sed 's#^\./##' | sort)

rules_1_to_4() {
    # --- 1. imports ---
    for f in "${files[@]}"; do
        from=$(rank "$f")
        if [ "$from" -lt 0 ]; then
            echo "layer: $f is outside tokens/, stores/, atoms/, molecules/, organisms/, pages/"
            fail=1
            continue
        fi
        dir=$(dirname "$f")
        while IFS= read -r target; do
            # std-widgets.slint and other library imports have no path of ours.
            case "$target" in std-widgets.slint) continue ;; esac
            resolved=$(realpath -m --relative-to="$ui" "$dir/$target")
            to=$(rank "$resolved")
            if [ "$to" -lt 0 ]; then
                echo "layer: $f imports $target, which is outside the layers"
                fail=1
            elif [ "$to" -gt "$from" ]; then
                echo "layer: $f imports $resolved from a higher layer"
                fail=1
            fi
        done < <(grep -oE '^\s*(import|export)\s*\{[^}]*\}\s*from\s*"[^"]+"' "$f" | sed -E 's/.*"([^"]+)"/\1/')
    done

    # --- 2. colour literals ---
    hex='#[0-9a-fA-F]{8}\b|#[0-9a-fA-F]{6}\b|#[0-9a-fA-F]{4}\b|#[0-9a-fA-F]{3}\b'
    for f in "${files[@]}"; do
        case "$f" in tokens/*) continue ;; esac
        # Drop `//` comments (a `//` inside a string is rare in our files), then list the colours.
        while IFS= read -r colour; do
            [ -z "$colour" ] && continue
            echo "colour: $f uses $colour; use a Theme token or a Fixed colour (ui/tokens/) instead"
            fail=1
        done < <(sed -E 's#//.*$##' "$f" | grep -oE "$hex" | tr 'A-F' 'a-f' | sort -u)
    done

    # --- 3. region colours ---
    mapfile -t flat < <(sed -nE 's/^\s*out property <(color|bool)> ([a-z-]+): content\..*/\2/p' tokens/theme.slint)
    if [ "${#flat[@]}" -eq 0 ]; then
        echo "region: no flat colour aliases found in tokens/theme.slint"
        fail=1
    fi
    names=$(IFS='|'; echo "${flat[*]}")
    for area in $rule3_areas; do
        case "$area" in
            atoms) area_files=(atoms/*.slint tokens/motion.slint) ;;
            molecules) area_files=(molecules/*.slint) ;;
            nav) area_files=("${nav_set[@]}") ;;
            call) area_files=("${call_set[@]}") ;;
            *)
                echo "region: unknown area '$area' in rule3_areas"
                fail=1
                continue
                ;;
        esac
        for f in "${area_files[@]}"; do
            if [ ! -f "$f" ]; then
                echo "region: $f (area $area) does not exist"
                fail=1
                continue
            fi
            while IFS= read -r name; do
                [ -z "$name" ] && continue
                echo "region: $f reads Theme.$name; read it from the c input"
                fail=1
            done < <(sed -E 's#//.*$##' "$f" | grep -oE "Theme\.($names)([^a-z0-9-]|$)" \
                | sed -E 's/^Theme\.([a-z-]+).*/\1/' | sort -u)
        done
    done

    # --- 4. unknown Theme and Fixed names ---
    # A read of a removed alias (`Theme.sidebar`, `Theme.card`) or a misspelt token only fails at
    # Slint compile time in CI; catch it here. Names are the properties each global declares.
    for global in Theme:tokens/theme.slint Fixed:tokens/fixed.slint; do
        gname=${global%%:*}
        gfile=${global#*:}
        # Properties and functions (`Theme.line(c)`).
        mapfile -t declared < <(sed -nE -e 's/^\s*(in |out |in-out )?property\s*<[^>]+>\s*([a-z][a-z0-9-]*).*/\2/p' \
            -e 's/^\s*(public\s+)?(pure\s+)?function\s+([a-z][a-z0-9-]*).*/\3/p' "$gfile" | sort -u)
        if [ "${#declared[@]}" -eq 0 ]; then
            echo "names: no properties found in $gfile"
            fail=1
            continue
        fi
        # A lookup table, not `printf | grep -q`: under pipefail an early grep exit is a false alarm.
        declare -A known=()
        for name in "${declared[@]}"; do known[$name]=1; done
        for f in "${files[@]}"; do
            while IFS= read -r name; do
                [ -z "$name" ] && continue
                if [ -z "${known[$name]:-}" ]; then
                    echo "names: $f reads $gname.$name, which $gfile does not declare"
                    fail=1
                fi
            done < <(sed -E 's#//.*$##' "$f" | grep -oE "\b$gname\.[a-z][a-z0-9-]*" \
                | sed -E "s/^$gname\.//" | sort -u)
        done
        unset known
    done

}
[ "$literals_only" -eq 1 ] || rules_1_to_4

# --- 5. literal ratchet ---
kinds=(radius text weight pad elev line size)
# The five kinds token-clean covers come first; `line` and `size` are counted only in these files
# (paths under ui/), the surfaces the edges seed covers and the files the layout choices size.
line_files="atoms/menu.slint atoms/dialog_frame.slint molecules/cards.slint organisms/message_row.slint
    organisms/composer.slint organisms/sidebar.slint"
size_files="organisms/chat_pane_header.slint organisms/chat_column.slint organisms/sidebar.slint
    organisms/app_rail.slint organisms/composer.slint"
lit_hint="is a literal; read a size role of Theme (ui/tokens/theme.slint) or end the line with // px-ok: <reason>"

# The awk program that counts the literals of the files it is given (`line_files` and `size_files`
# are space-separated lists, with a space at each end). Output, tab separated:
# `C path r t w p e l s` (the counts of a file), `D path line kind text` (each counted literal),
# `X path line reason` (each px-ok line) and `E path line` (a px-ok with no reason).
count_awk='
function trim(v) { gsub(/^[ \t]+|[ \t]+$/, "", v); return v }
function scan_kind(kind, re, is_weight,    rest, hit, after, cut, val, n, num, name) {
    rest = line
    while (match(rest, re)) {
        hit = substr(rest, RSTART, RLENGTH)
        after = substr(rest, RSTART + RLENGTH)
        cut = after
        if (index(cut, ";")) cut = substr(cut, 1, index(cut, ";") - 1)
        if (index(cut, "}")) cut = substr(cut, 1, index(cut, "}") - 1)
        val = cut
        n = 0
        if (is_weight) {
            # Spaces around the value, so every number has a character on each side.
            cut = " " cut " "
            while (match(cut, /[^A-Za-z0-9_.-][0-9]+[^A-Za-z0-9_.-]/)) {
                n++
                cut = substr(cut, RSTART + RLENGTH - 1)
            }
        } else {
            while (match(cut, /[0-9]*\.?[0-9]+px/)) {
                num = substr(cut, RSTART, RLENGTH - 2) + 0
                if (num > 0) n++
                cut = substr(cut, RSTART + RLENGTH)
            }
        }
        if (n > 0) {
            total[FILENAME, kind] += n
            name = hit
            sub(/^[^a-z]*/, "", name)
            sub(/[ \t]*:$/, "", name)
            printf "D\t%s\t%d\t%s\t%s: %s\n", FILENAME, FNR, kind, name, trim(val)
        }
        rest = after
    }
}
FNR == 1 {
    order[++nf] = FILENAME
    in_block = 0
    do_line = index(line_files, " " FILENAME " ") > 0
    do_size = index(size_files, " " FILENAME " ") > 0
}
{
    line = $0
    # Block comments, across lines too.
    if (in_block) {
        if (!index(line, "*/")) next
        line = substr(line, index(line, "*/") + 2)
        in_block = 0
    }
    while (match(line, /\/\*[^*]*\*+([^\/*][^*]*\*+)*\//)) {
        line = substr(line, 1, RSTART - 1) " " substr(line, RSTART + RLENGTH)
    }
    if (index(line, "/*")) {
        line = substr(line, 1, index(line, "/*") - 1)
        in_block = 1
    }
    if (match(line, /\/\/[ \t]*px-ok:.*$/)) {
        reason = substr(line, RSTART, RLENGTH)
        sub(/^\/\/[ \t]*px-ok:/, "", reason)
        reason = trim(reason)
        if (reason == "") printf "E\t%s\t%d\n", FILENAME, FNR
        else printf "X\t%s\t%d\t%s\n", FILENAME, FNR, reason
        next
    }
    sub(/\/\/.*$/, "", line)
    if (line !~ /radius|font-|padding|spacing|drop-shadow/ && !((do_line || do_size) && line ~ /width|height/)) next
    scan_kind("radius", "(^|[^a-z0-9-])border-radius[ \t]*:", 0)
    scan_kind("text", "(^|[^a-z0-9-])font-size[ \t]*:", 0)
    scan_kind("weight", "(^|[^a-z0-9-])font-weight[ \t]*:", 1)
    scan_kind("pad", "(^|[^a-z0-9-])(padding(-[a-z]+)?|spacing)[ \t]*:", 0)
    scan_kind("elev", "(^|[^a-z0-9-])drop-shadow-(blur|offset-[xy])[ \t]*:", 0)
    if (do_line) scan_kind("line", "(^|[^a-z0-9-])border-width[ \t]*:", 0)
    if (do_size) scan_kind("size", "(^|[^a-z0-9-])(min-)?(width|height)[ \t]*:", 0)
}
END {
    for (i = 1; i <= nf; i++) {
        f = order[i]
        printf "C\t%s\t%d\t%d\t%d\t%d\t%d\t%d\t%d\n", f, total[f, "radius"], total[f, "text"], total[f, "weight"], total[f, "pad"], total[f, "elev"], total[f, "line"], total[f, "size"]
    }
}'

# Counts the literals of every .slint file below directory $1 (outside tokens/ and fonts/), in the
# format of `count_awk`.
scan_tree() {
    (
        cd "$1"
        mapfile -t sf < <(find . -name '*.slint' -not -path './fonts/*' -not -path './tokens/*' | sed 's#^\./##' | sort)
        [ "${#sf[@]}" -gt 0 ] || exit 0
        LC_ALL=C awk -v line_files=" $(echo $line_files) " -v size_files=" $(echo $size_files) " "$count_awk" "${sf[@]}" \
            | LC_ALL=C sort -t$'\t' -k1,1 -k2,2 -k3,3n
    )
}

# Reads the `C` lines of scan file $1 into the associative array named $2: path ->
# "r t w p e l s", only for files with at least one literal.
load_counts() {
    local -n into=$2
    local tag path r t w p e l z
    while IFS=$'\t' read -r tag path r t w p e l z; do
        [ "$tag" = C ] || continue
        [ $((r + t + w + p + e + l + z)) -eq 0 ] || into[$path]="$r $t $w $p $e $l $z"
    done <"$1"
}

scan=$(mktemp)
base_tmp=""
trap 'rm -f "$scan"; [ -z "$base_tmp" ] || rm -rf "$base_tmp"' EXIT
scan_tree "$ui" >"$scan"
declare -A cur=()
declare -A base=()
declare -A renamed=()
load_counts "$scan" cur

if [ "$counts_only" -eq 1 ]; then
    for path in "${!cur[@]}"; do echo "$path ${cur[$path]}"; done | LC_ALL=C sort
    exit 0
fi

# The literals of one file and kind (all kinds when `kind` is empty), as the check names them.
show_literals() {
    awk -F'\t' -v f="$1" -v k="${2:-}" -v hint="$lit_hint" '$1 == "D" && $2 == f && (k == "" || $4 == k) {
        printf "literal: %s:%s: %s %s\n", $2, $3, $5, hint
    }' "$scan"
}

# The counts at the merge base: the tree of the merge base of HEAD and origin/dev (or of --base
# <rev>), or a directory given with --base-ui. A file Git reports as renamed is compared with its
# old path; a new file with nothing; a deleted file is ignored.
base_dir=$base_ui
base_what="the base"
if [ -z "$base_dir" ]; then
    if [ -z "$base_rev" ]; then
        base_rev=$(git -C "$repo" merge-base HEAD origin/dev 2>/dev/null || true)
    elif ! git -C "$repo" rev-parse --verify --quiet "$base_rev^{commit}" >/dev/null; then
        echo "literal: --base $base_rev is not a commit here"
        fail=1
        base_rev=""
    fi
    if [ -n "$base_rev" ]; then
        base_tmp=$(mktemp -d)
        git -C "$repo" archive "$base_rev" ":(glob)crates/ironteams/ui/**/*.slint" | tar -x -C "$base_tmp"
        base_dir=$base_tmp/crates/ironteams/ui
        echo "rule 5: counts compared with the merge base $(git -C "$repo" rev-parse --short "$base_rev")"
        while IFS=$'\t' read -r status old new; do
            case "$status" in R*) ;; *) continue ;; esac
            case "$old$new" in
                crates/ironteams/ui/*crates/ironteams/ui/*) renamed[${new#crates/ironteams/ui/}]=${old#crates/ironteams/ui/} ;;
            esac
        done < <(git -C "$repo" diff -M --name-status "$base_rev" -- crates/ironteams/ui)
    elif [ "$fail" -eq 0 ]; then
        # No merge base (a shallow checkout, a clone without origin/dev).
        if [ -n "${CI:-}" ]; then
            echo "literal: no merge base with origin/dev; fetch it (fetch-depth: 0) or pass --base <rev>"
            fail=1
        else
            echo "literal: no merge base with origin/dev, so the counts were not compared (pass --base <rev>)"
        fi
    fi
fi
if [ -n "$base_dir" ]; then
    base_scan=$(mktemp)
    scan_tree "$base_dir" >"$base_scan"
    load_counts "$base_scan" base
    rm -f "$base_scan"
    for rel in "${renames[@]:-}"; do
        [ -n "$rel" ] || continue
        renamed[${rel%%=*}]=${rel#*=}
    done
    declare -A seen=()
    for path in "${!cur[@]}"; do
        old=${renamed[$path]:-$path}
        read -r -a c <<<"${cur[$path]}"
        read -r -a b <<<"${base[$old]:-0 0 0 0 0 0 0}"
        for i in "${!kinds[@]}"; do
            if [ "${c[$i]}" -gt "${b[$i]}" ]; then
                echo "literal: $path has ${c[$i]} ${kinds[$i]} literals, $base_what has ${b[$i]}:"
                show_literals "$path" "${kinds[$i]}"
                fail=1
            fi
        done
    done
fi

# The files and folders that must have none at all.
lit_files=$(cut -f2 "$scan" | sort -u)
if [ -f "$clean_list" ]; then
    while read -r entry; do
        entry=${entry%%#*}
        entry=${entry%"${entry##*[![:space:]]}"}
        entry=${entry#"${entry%%[![:space:]]*}"}
        [ -n "$entry" ] || continue
        entry=${entry%/}
        matched=0
        while IFS= read -r f; do
            [ "$f" = "$entry" ] || [[ "$f" == "$entry"/* ]] || continue
            matched=1
            # Token-clean covers the five Phase 0 kinds only, not `line` and `size`.
            read -r -a c <<<"${cur[$f]:-0 0 0 0 0 0 0}"
            if [ $((c[0] + c[1] + c[2] + c[3] + c[4])) -gt 0 ]; then
                echo "token-clean: $f is listed in $clean_list but has literals:"
                for i in 0 1 2 3 4; do
                    [ "${c[$i]}" -eq 0 ] || show_literals "$f" "${kinds[$i]}"
                done
                fail=1
            fi
        done <<<"$lit_files"
        if [ "$matched" -eq 0 ]; then
            echo "token-clean: $clean_list names $entry, which matches no file under ui/"
            fail=1
        fi
    done <"$clean_list"
fi

px_ok=0
while IFS=$'\t' read -r tag path line reason; do
    case "$tag" in
        X)
            px_ok=$((px_ok + 1))
            echo "px-ok: $path:$line: $reason"
            ;;
        E)
            echo "literal: $path:$line: // px-ok: needs a reason after the colon"
            fail=1
            ;;
    esac
done <"$scan"

if [ "$fail" -ne 0 ]; then
    echo "check-ui-layers: FAILED"
    exit 1
fi
echo "check-ui-layers: OK (${#files[@]} files, ${#cur[@]} with literals, $px_ok px-ok)"
