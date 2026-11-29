# 33. Deleting an approved Kept File needs no re-read

Date: 2026-11-28

## Status

Accepted. Amends ADR 0010 for Kept Files only.

## Context

Planning a Kept File deletion reads every file whole, and approving it reads each whole twice more, on either side of
the rename into `.deleting`. A Source Set whose Repair converted thousands of disc-image ZIPs keeps thousands of large
originals, so the plan runs past an HTTP proxy's timeout and the approval would too. The reads apply ADR 0010's rule
that "a stamp from a path never authorizes a deletion", which guards a Conversion's original: there a mistake can
destroy the only copy of a Game. A Kept File is different: it was set aside because something else now stands for it,
it lies in a retention area no tool or Audit writes, and the Operator reviewed and approved deleting it.

## Decision

- **The plan reads no payload.** It records each Kept File's identity, size, modification time and change time from
  `fstat`, beside the SHA-256 recorded when it was kept.
- **Approval opens each file once** and deletes it only while that descriptor's identity, size, modification time and
  change time equal the plan's. The rename into `.deleting` and the unlink go through that descriptor's held stamp, as
  ADR 0024 does, with no hash.
- **Anything else is left kept**, and the outcome says why.
- A Conversion's original keeps ADR 0010 and ADR 0024's rules; recovery after a stop still hashes through a fresh
  descriptor.

## Consequences

- A file swapped into the retention area between plan and approval with the same identity and the same stamps would
  be deleted. On Linux that needs a change time that user space can't set, so only tampering with the store's own
  filesystem reaches it.
