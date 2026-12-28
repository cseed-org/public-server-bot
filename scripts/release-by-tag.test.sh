#!/bin/sh
# Tests release-by-tag.sh with made-up workflows, and then checks the real one.
set -eu
cd "$(dirname "$0")"

expect() { # what it tests, the expected start of each line; reads the workflow
  found="$(./release-by-tag.sh | sed 's/: .*//' | tr '\n' ',')"
  if [ "$found" != "$2" ]; then
    echo "$1: expected '$2' but found '$found'" >&2
    exit 1
  fi
}

workflow() { # the commands, the digest to attest
  printf '        run: |\n%s\n' "$1"
  printf '      - uses: actions/attest-build-provenance@0123 # v1\n        with:\n'
  printf '          subject-digest: %s\n' "$2"
}

create='docker buildx imagetools create'
join="$create --tag \"\$IMAGE:1\" --metadata-file joined.json \"\$IMAGE@\$AMD64\" \"\$IMAGE@\$ARM64\""
joined='${{ steps.join.outputs.digest }}'

workflow "$join" "$joined" | expect 'by digest' ''
workflow "$create --tag \"\$IMAGE:1\" \\
  \"\$IMAGE@\$AMD64\" \\
  \"\$IMAGE@\$ARM64\"" "$joined" | expect 'by digest, on several lines' ''
workflow "$create --tag=\"\$tag\" --metadata-file=joined.json \"\$IMAGE@\$AMD64\"" "$joined" |
  expect 'options with =' ''
workflow "$create --tag=\"\$tag\" \"\$tag-amd64\"" "$joined" |
  expect 'by tag, options with =' 'joins by tag,'
workflow "$create --tag \"\$tag\" \"\$tag-amd64\" \"\$tag-arm64\"" "$joined" |
  expect 'by tag' 'joins by tag,'
workflow "$create --tag \"\$tag\" \\
  \"\$IMAGE@\$AMD64\" \\
  \"\$tag-arm64\"" "$joined" | expect 'one by tag, on several lines' 'joins by tag,'
workflow "$create --tag \"\$tag\"" "$joined" | expect 'no images' 'joins nothing,'
workflow "docker manifest create \"\$tag\" \"\$tag-amd64\"
$join" "$joined" | expect 'another command' 'joins by tag,'
workflow "$join
digest=\"\$(docker buildx imagetools inspect \"\$tag\" --format '{{.Manifest.Digest}}')\"" "$joined" |
  expect 'the digest of a tag' 'looks up a tag,'
workflow "docker buildx imagetools inspect \"\$IMAGE@\$AMD64\"
$join" "$joined" | expect 'an image by digest' ''
workflow "docker buildx imagetools inspect \"\$IMAGE@\$AMD64\" && docker buildx imagetools inspect \"\$tag\"
$join" "$joined" | expect 'a digest and a tag' 'looks up a tag,'
workflow "if docker buildx imagetools inspect \"\$tag\"; then
$join" "$joined" | expect 'whether a tag exists' ''
workflow "$join" '${{ steps.other.outputs.digest }}' |
  expect 'another digest' 'attests another image,'
workflow "$join" "$joined" | grep -v subject-digest |
  expect 'no digest' 'a proof without a digest,'
expect 'an empty workflow' 'no join found,no proof found,' < /dev/null

found="$(./release-by-tag.sh < ../.github/workflows/release.yml)"
if [ -n "$found" ]; then
  echo "release.yml: $found" >&2
  exit 1
fi
echo 'release.yml joins and attests by digest'
