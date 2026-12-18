# The accuracy oracles (docs/plan.md §8): MuPDF and PDFium, render-only, test-only. Never linked,
# never shipped, and never in the dev image: they read malicious files, so tools/oracle-render runs
# this image with no network, a read-only root, no capabilities, no new privileges, a pid and
# memory cap, the corpus read-only and only an output directory writable. It never mounts the
# repository, .git, credentials or any agent socket.
FROM ubuntu:26.04@sha256:c098726dd9b9733f3e885f8de0ef375206a311b0a317eadc40d347b1115fb944

# Every artifact of this image is this project's: the label marks the image (and its containers),
# and each RUN starts with `: mainsheet-oracle` so its build-cache records are ours alone (no other
# project's identical RUN line shares them). tools/docker-clean removes the obsolete ones.
LABEL org.odclcslkrpb5k.mainsheet.image=oracle

ARG APT_SNAPSHOT=20261020T000000Z
# PDFium, as the pypdfium2 wheel (BSD-3-Clause / Apache-2.0; bundles PDFium's own build).
ARG PYPDFIUM2_URL=https://files.pythonhosted.org/packages/c8/e5/2e668bc1bc6fe22f9006694b5571a2dd2c9b874d6a21d16ee839c8f7f6ea/pypdfium2-5.15.2-py3-none-manylinux_2_17_x86_64.manylinux2014_x86_64.whl
ARG PYPDFIUM2_SHA256=dc31aea5b0fb9fefc9b537a65f4113980b2c40798445736a7e6565bc85161e37

RUN : mainsheet-oracle \
 && apt-get update --error-on=any \
 && apt-get install -y --no-install-recommends ca-certificates \
 && apt-get update --error-on=any --snapshot "${APT_SNAPSHOT}" \
 && apt-get install -y --no-install-recommends --snapshot "${APT_SNAPSHOT}" \
      mupdf-tools python3 curl unzip \
 && curl -fsSL -o /tmp/pdfium.whl "${PYPDFIUM2_URL}" \
 && echo "${PYPDFIUM2_SHA256}  /tmp/pdfium.whl" | sha256sum -c - \
 && mkdir -p /opt/pypdfium2 && unzip -q /tmp/pdfium.whl -d /opt/pypdfium2 \
 && rm -f /tmp/pdfium.whl \
 && apt-get purge -y curl unzip && apt-get autoremove -y \
 && rm -rf /var/lib/apt/lists/*

ENV PYTHONPATH=/opt/pypdfium2 PYTHONDONTWRITEBYTECODE=1
COPY oracle-render.py /usr/local/bin/oracle-render.py
RUN : mainsheet-oracle \
 && mutool -v 2>&1 | head -n1 && python3 -c 'import pypdfium2; print(pypdfium2.PYPDFIUM_INFO, pypdfium2.PDFIUM_INFO)'
ENTRYPOINT ["python3", "/usr/local/bin/oracle-render.py"]
