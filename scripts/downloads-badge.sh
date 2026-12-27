#!/usr/bin/env bash
# Writes the README's download counter (an SVG) to the file given: every
# download of every release, as GitHub counts them. Needs gh, signed in.
set -euo pipefail
out="$1"
repo="${GITHUB_REPOSITORY:-YupBash/geng-fi}"
counts=$(gh api --paginate "repos/$repo/releases?per_page=100" --jq '.[].assets[].download_count')
total=$(awk '{ t += $1 } END { print t + 0 }' <<<"$counts")
# Nothing counted: keep the previous badge rather than showing 0.
[ "$total" -gt 0 ] || { echo "no downloads counted" >&2; exit 1; }
text=$(awk -v n="$total" 'BEGIN { s = n ""; while (length(s) > 3) { r = " " substr(s, length(s) - 2) r; s = substr(s, 1, length(s) - 3) } print s r }')
left=70
right=$((14 + 7 * ${#text}))
width=$((left + right))
cat >"$out" <<SVG
<svg xmlns="http://www.w3.org/2000/svg" width="$width" height="20" role="img" aria-label="downloads: $text">
<title>downloads: $text</title>
<path fill="#120B22" d="M0 0h${left}v20H0z"/><path fill="#C4B5FD" d="M${left} 0h${right}v20H${left}z"/>
<g font-family="Verdana,Geneva,DejaVu Sans,sans-serif" font-size="11" text-anchor="middle">
<text x="$((left / 2))" y="14" fill="#fff">downloads</text>
<text x="$((left + right / 2))" y="14" fill="#333">$text</text>
</g>
</svg>
SVG
echo "$total downloads"
