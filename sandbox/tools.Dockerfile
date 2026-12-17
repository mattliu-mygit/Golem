# The image Golem's tool-using calls run in on an execution provider (`[golem] tools_image`): the
# Smol runtime's guest as a container image. Debian slim with `devin` in ~/.local/bin, where
# Devin's installer puts it, on PATH, and the tools an agent with a shell expects. Commands run
# as root. No login is baked in: each environment gets Devin's login as the provider secret
# DEVIN_CREDS, which eevee's login step writes under the run's own home in the environment
# (/tmp/eevee-run-<random>/home, Devin's HOME for the call), not under /root. /in and /out are
# made here; each call, through eevee, puts the item's files read-only at /in, the arm's skill
# read-only at /skill, and an empty /out, and reads the answer from /out/answer.json and the
# transcript only as perl (Debian's perl-base, in every Debian image, with Fcntl) prints them
# without the login. README.md ("Run calls on an execution provider") says how to build and push
# it.
FROM node:22-bookworm-slim

# The npm package carries Devin's Linux binaries; it is the version Golem was checked with.
# Devin's static downloads keep only recent versions, so the package pins it instead.
ARG DEVIN_VERSION=3000.11.234

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl git python3 ripgrep \
 && rm -rf /var/lib/apt/lists/*

ENV HOME=/root
ENV PATH=/root/.local/bin:$PATH

RUN npm install -g --prefix /root/.local --no-audit --no-fund "devin@${DEVIN_VERSION}" \
 && npm cache clean --force \
 && devin --version \
 && perl -MFcntl -e 1 \
 && mkdir -p /in /out /workspace

WORKDIR /workspace
