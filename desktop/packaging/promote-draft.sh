#!/bin/bash
set -euo pipefail
RELEASE_ID=$(jq -er .release_id promotion.json)
draft=$(gh api "repos/$GH_REPO/releases/$RELEASE_ID")
# Re-fetch asset IDs/digests directly before publication. A stale or edited draft fails closed.
jq -en --argjson release "$draft" --slurpfile audit promotion.json '
  $audit[0] as $a | $a.files as $files |
  $release.draft and $release.id == $a.release_id and $release.tag_name == $a.tag and
  $release.target_commitish == $a.sha and ($release.assets | length) == ($files | length) and
  all($release.assets[]; .state == "uploaded" and .id == $a.asset_ids[.name] and .digest == ("sha256:" + $files[.name]))'
refs=$(gh api "repos/$GH_REPO/git/matching-refs/tags/v$VERSION")
jq -e --arg tag "refs/tags/v$VERSION" --arg sha "$SHA" 'all(.[] | select(.ref == $tag); .object.sha == $sha)' <<<"$refs"
releases=$(gh api --paginate --slurp "repos/$GH_REPO/releases?per_page=100")
highest=$(jq -r '.[][] | select(.draft == false and .prerelease == false) | .tag_name |
  select(test("^v[0-9]+\\.[0-9]+\\.[0-9]+$")) | .[1:]' <<<"$releases" | sort -V | tail -1)
latest=false
if [[ "$(printf '%s\n' "$highest" "$VERSION" | sort -V | tail -1)" == "$VERSION" ]]; then latest=true; fi
published=$(gh api --method PATCH "repos/$GH_REPO/releases/$RELEASE_ID" -F draft=false -f "make_latest=$latest")
jq -e --argjson prior "$draft" '
  def inventory: [.assets[] | {id, name, state, digest}] | sort_by(.id);
  .draft == false and .id == $prior.id and .tag_name == $prior.tag_name and
  .target_commitish == $prior.target_commitish and inventory == ($prior | inventory)' <<<"$published"
# Anonymous client probes the actual public channel after the transition.
probe=$(mktemp -d)
trap 'rm -rf "$probe"' EXIT
while IFS=$'\t' read -r name url; do
  curl --proto '=https' --proto-redir '=https' --fail --location --silent --show-error --output "$probe/file" "$url"
  expected=$(jq -r --arg file "$name" '.files[$file]' promotion.json)
  test "$(sha256sum "$probe/file" | cut -d ' ' -f 1)" = "$expected"
  if [[ "$name" == latest.json ]]; then cp "$probe/file" "$probe/manifest"; fi
done < <(jq -r '.assets[] | [.name,.browser_download_url] | @tsv' <<<"$published")
if [[ "$latest" == true ]]; then
  channel="https://github.com/$GH_REPO/releases/latest/download/latest.json"
  matched=false
  for delay in 0 2 5 10; do
    sleep "$delay"
    if curl --proto '=https' --proto-redir '=https' --fail --location --silent --show-error --max-time 30 \
        --output "$probe/channel" "$channel" && cmp -s "$probe/channel" "$probe/manifest"; then
      matched=true
      break
    fi
  done
  if [[ "$matched" != true ]]; then
    echo "The public updater endpoint does not serve the verified manifest for v$VERSION." >&2
    exit 1
  fi
fi
updater_assets=$(jq -er --slurpfile manifest "$probe/manifest" '
  [$manifest[0].platforms[].url] as $urls | .assets[] |
  select(.url as $url | $urls | index($url)) | [.url,.name] | @tsv' <<<"$published")
while IFS=$'\t' read -r url name; do
  curl --proto '=https' --proto-redir '=https' --fail --location --silent --show-error -H 'Accept: application/octet-stream' --output "$probe/update" "$url"
  test "$(sha256sum "$probe/update" | cut -d ' ' -f 1)" = "$(jq -r --arg name "$name" '.files[$name]' promotion.json)"
done <<<"$updater_assets"
