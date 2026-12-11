# Smol Machines upstream observations

These are minimal local reproductions for behavior that may be useful to report
upstream. They are not Golem product guarantees.

Environment: Apple Silicon macOS, local `.smolmachine` image, observed
2026-07-26.

## CLI 1.6.6 delays completed guest commands

```bash
smol machine create --name latency-smoke --from image.smolmachine --net
smol machine start --name latency-smoke --local
time smol machine exec --name latency-smoke --local -- true
```

The guest command completed immediately, but the CLI returned after 61.93
seconds. With CLI 1.6.13, the same command returned in 0.09 seconds.

Status: fixed by upgrading the required CLI version to 1.6.13.

## CLI deletion leaves the local image mounted

With both CLI 1.6.6 and 1.6.13:

```bash
smol machine rm --name latency-smoke --yes --local
```

The command exited successfully but warned:

```text
Warning: failed to clean up data directory: Resource busy (os error 16)
```

`smol machine ls --local --json` was empty, while `hdiutil info` still showed
the VM's `layers-cs.sparseimage` attached and its APFS volume remained mounted.
The cache directory also remained. Smol SDK 1.6.13 `Machine.delete()` cleaned
the OCI/base machines it created, but the SDK cannot create from this portable
artifact for an equivalent comparison.

Status: Golem detaches and removes only the exact deleted machine directory
returned by `smol machine data-dir`.

## CLI 1.6.13 interactive stdin upload reports false success

```bash
printf archive |
  smol machine exec --name latency-smoke --local --interactive -- \
    dd of=/tmp/workspace.tar status=none
smol machine exec --name latency-smoke --local -- \
  test -f /tmp/workspace.tar
```

The `dd` invocation exited successfully, but the file did not exist. The
equivalent SDK `Machine.write_file()` call created the file correctly with the
requested mode.

Status: Golem passes bounded base64 through `--secret-env` indirection to
`machine exec`; payload bytes are not present in process arguments.

## CLI 1.6.13 copy reports success without updating a running guest

```bash
smol machine cp --local proof.txt latency-smoke:/tmp/proof.txt
smol machine exec --name latency-smoke --local -- test -f /tmp/proof.txt
```

The copy command printed `Uploaded ...` and exited successfully. The running
guest did not contain the file. Copying to a stopped machine is rejected because
the machine must be running.

Status: Golem does not use `machine cp`.

## CLI 1.6.13 can intermittently fail an immediate exec without diagnostics

Across repeated create/start/exec/delete preflights, one bounded file-transfer
`machine exec` returned nonzero with empty stdout and stderr. The same preflight
passed immediately before and after, and no guest command or input changed.

Status: Golem retries only its idempotent fixed-offset file-transfer commands
up to three times. Agent execution is never retried by this workaround.

## SDK 1.6.13 local creation silently ignores `MachineConfig.image`

```python
from smol import Machine, MachineConfig

machine = Machine.create(
    MachineConfig(
        name="sdk-image-smoke",
        image="registry.example/runtime@sha256:complete-digest",
        persistent=True,
    )
)
try:
    result = machine.exec(["test", "-x", "/usr/local/bin/codex"])
    assert result.exit_code == 0, result
finally:
    machine.delete()
```

The local SDK transport's `_native_config` omits `MachineConfig.image`, so
creation succeeded but the guest contained the base filesystem rather than the
pinned image. The same happened with an absolute `.smolmachine` path, and the
expected harness executable was absent. Connecting the SDK to a CLI-created
portable machine with the same name exposed the base filesystem and stopped the
CLI-created packaged VM.

Status: Golem does not use the SDK until it can create a local machine from
the pinned runtime image.

## SDK 1.6.13 execution cannot be interrupted from another Python thread

```python
import threading
import time

from smol import Machine

machine = Machine.create()
observed = []


def watchdog():
    time.sleep(1)
    observed.append(time.monotonic())


thread = threading.Thread(target=watchdog)
thread.start()
started = time.monotonic()
machine.exec(["sleep", "10"])
thread.join()
machine.delete()
assert observed[0] - started < 2
```

A native `machine.exec(["sleep", "10"])` call prevented the Python thread
requesting cancellation from running until the guest command completed. The
equivalent CLI subprocess could be terminated immediately by the host.

Status: Golem uses a CLI subprocess for long-running agent execution.

## CLI 1.32.2 observations

Environment: Apple Silicon macOS, CLI 1.32.2 (engine smolvm 1.32.2), observed
2026-11-03.

- `smol --version` prints `smol 1.32.2 (engine smolvm 1.32.2)`. Golem reads
  the leading version and ignores the rest.
- A machine created with `--net` cannot pull an image from a registry on the
  host loopback. `smol machine start` fails with `crane manifest failed: ...
  dial tcp [::1]:5001: connect: permission denied` for both `localhost` and
  `127.0.0.1`; the same machine created without `--net` pulls the image.
  `smol pack create --image` pulls the same way and fails the same way.
- `smol pack create` needs `mkfs.ext4` (`brew install e2fsprogs`, which is
  keg-only, so put `$(brew --prefix e2fsprogs)/sbin` on `PATH`) and a smolvm
  binary as the artifact stub. The CLI bundle does not include one; pass the
  `smolvm` file from the matching smolvm release with `--stub`, which
  `--help` does not list.
- Chunked file transfer and macOS cleanup work: an 800 KB file round-tripped
  byte for byte, and after deletion no disk image stayed attached and the
  cache directory was gone.

Status: a local runtime is built by creating a machine from a public base image
with `--net`, installing the harness CLI inside it, stopping it, and packing it
with `smol pack create --from-vm <name> --stub <smolvm>`. The resulting
`.smolmachine` file is used as the runtime `image` with its file digest.

## CLI 1.39.2 revalidation

Environment: Apple Silicon macOS, CLI 1.39.2 (engine smolvm 1.39.2) installed to
a temporary prefix, image `alpine`, observed 2026-12-04.

| Issue above | 1.39.2 |
| --- | --- |
| 1.6.6 delays completed guest commands | fixed: `exec -- true` returned in 0.06 s |
| Deletion leaves the local image mounted | fixed: after `machine rm`, `hdiutil info` lists no `layers-cs` image |
| Interactive stdin upload reports false success | fixed: `printf archive \| exec --interactive -- dd of=/tmp/w.tar` created the file |
| `machine cp` reports success without updating a running guest | fixed: the copied file exists in the running guest |
| Intermittent immediate exec failure | not checked (not reproducible on demand) |
| SDK ignores `MachineConfig.image`; SDK exec not interruptible | not checked (Golem uses the CLI) |
| `--net` machine cannot pull from a host-loopback registry | not checked |

Also checked: `-v host:/in:ro` is readable and not writable, `-v host:/out:rw`
writes reach the host, and `--net --allow-host api.github.com` reaches GitHub
while `example.com` fails to resolve (`--allow-host` "implies --net").

Status: Golem's chunked `--secret-env` transfer, transfer retries, and disk
image detach are no longer needed on 1.39.2, but stay while Golem accepts
CLI 1.6.13 and newer. Raising the minimum to 1.39.2 would allow removing them.

## CLI 1.32.2 branching, labels, and allowed hosts

Environment: Apple Silicon macOS under heavy load, CLI 1.32.2 (engine smolvm 1.32.2), the
446 MB `codex-0.162.1-python3.smolmachine` runtime, observed 2026-12-10.

- Creating a machine from the `.smolmachine` took 10 to 277 seconds across six tries (the
  machine's load average was 25 to 170); `machine start` took 1 to 8 seconds.
- `machine start --branchable` then `machine branch --from <source> --name <child> --local` made a
  running child in 0.3 to 0.5 seconds, four at once in 1.7 seconds. A file one child wrote was
  absent from another; the source's read-only `-v` folder was readable in the child.
  `machine branch` takes no `-v` (children inherit the source's folders), and the source can't be
  deleted while a child exists (`has dependent fork(s) ... delete descendants first`).
- `machine create --label golem=bench` succeeded, but `machine ls --json` and
  `machine status --json` showed `"labels": {}`.
- `--allow-host api.devin.ai`, with or without `--net`, did not limit traffic: in a machine made
  from the `.smolmachine`, `fetch("https://example.com")` returned 200. The 1.39.2 check above
  (`--net --allow-host api.github.com` blocking example.com) used the `alpine` image.

Status: tool-using experiment calls branch one warm machine per skill folder and move their files
through guest commands. Golem names machines after their owner instead of labeling them. The
allowed-hosts limit is not in effect on 1.32.2 with this runtime; see the next section.

## Allowed hosts by CLI release

Environment: Apple Silicon macOS, the same `.smolmachine` runtime, each release's bundle from
GitHub, observed 2026-12-11. Each check ran Golem's commands for a tool-using call:
`machine create --from <runtime> --net --allow-host api.devin.ai --allow-host app.devin.ai`,
`machine start --branchable`, `machine branch`, then, in the warm machine and the branch, Node
fetched `https://api.devin.ai` and `https://example.com` and opened TCP to example.com's IPv4
address on port 443.

| CLI | api.devin.ai | example.com by name | example.com's address |
| --- | --- | --- | --- |
| 1.32.2, 1.32.3, 1.32.4 | HTTP 404 | HTTP 200 | connected |
| 1.35.0 | HTTP 404 | `ENOTFOUND` | `ECONNREFUSED` |
| 1.36.1 | the source machine failed to boot (`boot process exited (code 2)`) | | |
| 1.40.5 | HTTP 404 | `ENOTFOUND` | `ECONNREFUSED` |

No CLI release came between 1.32.4 and 1.35.0. 1.37.3 through 1.40.4 were not checked.

Status: tool-using calls need CLI 1.35.0 or newer (`MIN_TOOLS_SMOL_VERSION`). The ignored test
`a_real_branch_reaches_the_model_api_and_not_example_com` repeats the check through Golem's own
machine code. The limit is by address after resolving the allowed names, so a site sharing an
allowed host's CDN addresses stays reachable
([smolvm#2282](https://github.com/smol-machines/smolvm/issues/2282)). `app.devin.ai` resolves to
CloudFront addresses, so other CloudFront sites may be reachable through them; not checked.
