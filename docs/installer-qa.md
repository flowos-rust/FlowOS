# Repeatable virtual installer validation

Use the original Rust release kernel and produce a SHA-pinned trial and matching
standalone installer with the documented build-media procedure. The guest
harness creates its own unique regular image files and never accepts an existing
disk as a destination:

```sh
python3 tests/installer_qemu.py \
  --code /path/to/OVMF_CODE_4M.fd --vars /path/to/OVMF_VARS_4M.fd \
  --trial /path/to/rebuilt-trial.img --trial-sha256 TRIAL_SHA256 \
  --installer /path/to/installer.img --installer-sha256 INSTALLER_SHA256 \
  --out /path/to/new-evidence-directory
```

Install on a 512 MiB blank virtual NVMe disk. Verify protective MBR type and
length, both GPT header/table CRCs, primary/backup agreement, partition
ranges and every byte of the two partitions. Boot the installed image as a
virtual SATA AHCI disk with no installer attached; the original installed disk
is protected using a snapshot. Separately attempt installation on a new disk
with existing nonzero data: expect an explicit refusal and the exact same
whole-file hash. Both supplied media must retain their pinned hashes. The
harness emits serial logs, PPM screenshots and a JSON receipt; a failure is
an error rather than a success receipt.

These are virtual hardware tests only; the user's original Windows disk and
personal files must never be used. Successful results are not a physical
installation, device support, or wider application compatibility claim.
