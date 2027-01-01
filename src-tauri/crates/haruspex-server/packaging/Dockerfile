# The haruspex-server container image, built from a release tarball
# (scripts/package-server.sh). See docs/server.md ("Run the container image").
#
# The build context is a folder holding this file, entrypoint.sh, chromium/ and exactly
# one haruspex-server-*.tar.gz; scripts/server-image.sh stages one and builds.
#
# The tarball needs a glibc as new as Ubuntu 25.10's, which the release is
# built on. 26.04 is the LTS after it.

ARG BASE=ubuntu:26.04

FROM ${BASE} AS unpack
COPY haruspex-server-*.tar.gz /tmp/
RUN mkdir -p /opt/haruspex-server \
    && tar -xzf /tmp/haruspex-server-*.tar.gz -C /opt/haruspex-server --strip-components=1 \
    && rm /opt/haruspex-server/haruspex-server.service /opt/haruspex-server/apparmor-haruspex-server \
        /opt/haruspex-server/install.sh

FROM ${BASE}
ARG VERSION=dev

LABEL org.opencontainers.image.title="haruspex-server" \
      org.opencontainers.image.description="Haruspex with no window: a private local AI server for the browser" \
      org.opencontainers.image.source="https://github.com/tmac1973/haruspex" \
      org.opencontainers.image.documentation="https://github.com/tmac1973/haruspex/blob/main/docs/server.md" \
      org.opencontainers.image.licenses="GPL-3.0-only" \
      org.opencontainers.image.version="${VERSION}"

# ca-certificates for model downloads and web search; the Vulkan loader and
# Mesa's drivers for llama-server, whisper-server and sd-server on an AMD or
# Intel GPU; git for Code sessions; tini to reap the sidecars' children. The
# libraries are the ones the tarball's sidecars take from the system: OpenMP
# (llama.cpp, whisper.cpp), Opus and the sound libraries (koko, ffmpeg) and
# fontconfig and FreeType (melt's Qt).
#
# The last five lines are for the Chromium that the Browser (Playwright) MCP
# server downloads: the libraries it takes from the system, and fonts for its
# pages and screenshots (Arial's metrics, and emoji). To see what a newer
# Chromium misses, run ldd on its chrome in the container.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates git openssh-client libvulkan1 mesa-vulkan-drivers tini \
        libgomp1 libopus0 libasound2t64 libpulse0 libfontconfig1 libfreetype6 \
        libatk-bridge2.0-0t64 libatk1.0-0t64 libatspi2.0-0t64 libcairo2 libcups2t64 \
        libgbm1 libglib2.0-0t64 libnspr4 libnss3 libpango-1.0-0 \
        libxcomposite1 libxdamage1 libxext6 libxfixes3 libxkbcommon0 libxrandr2 \
        fonts-liberation \
        fonts-noto-color-emoji \
    && rm -rf /var/lib/apt/lists/*

# Chromium, for browser-assisted search. Ubuntu's own package only installs a
# snap, so it is Debian's, from Debian's security updates; the pin
# keeps every library Ubuntu has Ubuntu's. Chrome isn't ours to pass on.
RUN apt-get update \
    && apt-get install -y --no-install-recommends debian-archive-keyring \
    && for suite in "debian trixie" "debian-security trixie-security"; do \
        echo "deb [signed-by=/usr/share/keyrings/debian-archive-keyring.gpg]" \
            "http://deb.debian.org/$suite main"; \
    done > /etc/apt/sources.list.d/debian.list \
    && printf 'Package: *\nPin: release o=Debian\nPin-Priority: 100\n' \
        > /etc/apt/preferences.d/debian \
    && apt-get update \
    && apt-get install -y --no-install-recommends chromium \
    && rm -rf /etc/apt/sources.list.d/debian.list /etc/apt/preferences.d/debian \
        /var/lib/apt/lists/* \
    && chromium --version
# What keeps it from contacting Google by itself.
COPY chromium/policy.json /etc/chromium/policies/managed/haruspex.json
COPY chromium/flags /etc/chromium.d/haruspex

# A fixed uid, so a bind-mounted folder can be given to it (chown 10001).
RUN groupadd --system --gid 10001 haruspex \
    && useradd --system --uid 10001 --gid haruspex --home-dir /var/lib/haruspex-server \
        --shell /usr/sbin/nologin haruspex \
    && install -d -o haruspex -g haruspex /var/lib/haruspex-server /srv/haruspex

COPY --from=unpack /opt/haruspex-server /opt/haruspex-server

# Sidecars built on a newer distribution than ${BASE} want a newer glibc, and
# without this they would only fail when somebody uses them. The release's are
# built on an older one.
RUN newer="$(find /opt/haruspex-server -name node-modules -prune \
        -o -type f \( -perm /111 -o -name '*.so*' \) -exec ldd {} + 2>&1 \
        | grep 'version .* not found' | sort -u)"; \
    if [ -n "$newer" ]; then \
        echo "$newer" >&2; \
        echo "These need newer libraries than the base image has. Pack the tarball with a" \
            "release's sidecars, or build with a newer --base." >&2; \
        exit 1; \
    fi

# The server's own Node and npm under the names a project's commands use, for
# agents and the Shell tab. npm's scripts start with `#!/usr/bin/env node`.
RUN npm=/opt/haruspex-server/binaries/node-modules/npm/bin \
    && ln -s /opt/haruspex-server/haruspex-node /usr/local/bin/node \
    && ln -s "$npm/npm-cli.js" /usr/local/bin/npm \
    && ln -s "$npm/npx-cli.js" /usr/local/bin/npx \
    && node --version && npm --version && npx --version \
    && rm -rf /root/.npm

COPY entrypoint.sh /usr/local/bin/haruspex-entrypoint

ENV HARUSPEX_DATA_DIR=/var/lib/haruspex-server \
    LANG=C.UTF-8

USER haruspex
WORKDIR /var/lib/haruspex-server
# The data folder (database, models, caches, certificate) and each user's own
# folder (--workspaces). Mount both, or an upgrade starts empty.
VOLUME ["/var/lib/haruspex-server", "/srv/haruspex"]
EXPOSE 8788

ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/haruspex-entrypoint"]
