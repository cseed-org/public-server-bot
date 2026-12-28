#!/bin/sh
# Prints each place where a release workflow joins or attests an image by its tag, not its digest.
# A tag can change between two steps. A digest names one image.
#
# Reads the workflow. It also prints a join or a proof that it does not find or understand.
set -eu

awk '
  function report(problem) { print problem ": " command }

  function check_join(rest,   words, count, i, sources) {
    gsub(/ (-t|--tag|--metadata-file)=[^ ]+/, "", rest)
    count = split(rest, words, " ")
    for (i = 1; i <= count; i++) {
      if (words[i] ~ /^(-t|--tag|--metadata-file)$/) { i++; continue }
      sources++
      if (words[i] !~ /@(sha256:|\$)/) { report("joins by tag"); return }
    }
    if (!sources) report("joins nothing")
  }

  /^[ \t]*#/ { next }
  { command = command $0 }
  sub(/\\$/, "", command) { next }
  {
    gsub(/[ \t]+/, " ", command)
    sub(/^ /, "", command)

    if (match(command, /imagetools create/)) {
      joins++
      check_join(substr(command, RSTART + RLENGTH))
    }
    if (command ~ /docker manifest (create|push)/) report("joins by tag")
    # The release may inspect a digest, or ask whether a tag exists, but not what the tag names.
    lookups = command
    gsub(/imagetools inspect "[^" ]*@(sha256:|\$)[^" ]*"/, "", lookups)
    sub(/^if docker buildx imagetools inspect "[^" ]*"; then$/, "", lookups)
    if (lookups ~ /(imagetools|manifest|image|docker) inspect/) report("looks up a tag")

    if (command ~ /uses: actions\/attest/) proofs++
    if (command ~ /^subject-digest: /) {
      digests++
      if (command != "subject-digest: ${{ steps.join.outputs.digest }}") report("attests another image")
    }
    command = ""
  }

  END {
    if (!joins) print "no join found"
    if (!proofs) print "no proof found"
    if (proofs != digests) print "a proof without a digest"
  }
'
