# The image Golem's draft and judge calls run in on an execution provider (`[golem] calls_image`):
# Debian slim with the four CLIs experiment steps call, at the versions Golem was checked with,
# and python3. Commands run as root, so the call folders Golem puts, which keep the Mac's file
# modes and owner, are readable and writable. No login is baked in: each call's environment gets
# its CLI's login as a provider secret. README.md ("Run calls on an execution provider") says
# how to build and push it.
FROM node:22-bookworm-slim

ARG CLAUDE_CODE_VERSION=2.1.314
ARG CODEX_VERSION=0.162.1
ARG DEVIN_VERSION=3000.11.234
ARG CURSOR_AGENT_VERSION=2026.12.04-3564be9

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl python3 \
 && rm -rf /var/lib/apt/lists/*

RUN npm install -g --no-audit --no-fund \
      "@anthropic-ai/claude-code@${CLAUDE_CODE_VERSION}" \
      "@openai/codex@${CODEX_VERSION}" \
      "devin@${DEVIN_VERSION}" \
 && npm cache clean --force

# Cursor's `agent`, from the package its installer (https://cursor.com/install) downloads, pinned.
RUN arch="$(uname -m)"; case "$arch" in x86_64) arch=x64 ;; aarch64) arch=arm64 ;; esac; \
    dir="/opt/cursor-agent/${CURSOR_AGENT_VERSION}"; mkdir -p "$dir" \
 && curl -fsSL "https://downloads.cursor.com/lab/${CURSOR_AGENT_VERSION}/linux/${arch}/agent-cli-package.tar.gz" \
    | tar --strip-components=1 -xzf - -C "$dir" \
 && ln -s "$dir/cursor-agent" /usr/local/bin/agent \
 && ln -s "$dir/cursor-agent" /usr/local/bin/cursor-agent

# perl (Debian's perl-base, which every Debian image has, with Fcntl) prints what Golem reads
# back without the login, so the login never leaves the environment.
RUN claude --version && codex --version && devin --version && agent --version && python3 --version \
 && perl -MFcntl -e 1

WORKDIR /workspace
