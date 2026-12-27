# The PostScript oracle (docs/plan-postscript.md §8): Ghostscript, render-only, test-only. Never linked, never
# shipped, and in no other image: it reads files that count as hostile, so it is run with no network, a read-only
# root, no capabilities, no new privileges, a pid and memory cap, the corpus read-only and only an output directory
# writable. It never mounts the repository, .git, credentials or any agent socket.
FROM ubuntu:26.04@sha256:c098726dd9b9733f3e885f8de0ef375206a311b0a317eadc40d347b1115fb944

LABEL org.odclcslkrpb5k.mainsheet.image=ps-oracle

ARG APT_SNAPSHOT=20261020T000000Z

RUN : mainsheet-ps-oracle \
 && apt-get update --error-on=any \
 && apt-get install -y --no-install-recommends ca-certificates \
 && apt-get update --error-on=any --snapshot "${APT_SNAPSHOT}" \
 && apt-get install -y --no-install-recommends --snapshot "${APT_SNAPSHOT}" ghostscript poppler-utils python3 \
 && rm -rf /var/lib/apt/lists/*
