# USB storage transport milestone

Flow's xHCI driver now recognizes a USB Mass Storage transparent-SCSI
Bulk-Only Transport interface (class 08, subclass 06, protocol 50, LUN 0,
alternate setting zero, USB 2.0 full/high speed). It configures separate
bulk IN/OUT rings before arming the HID keyboard/mouse interrupt rings.

The boot probe sends only read-only SCSI commands: INQUIRY,
READ CAPACITY(10), optional REQUEST SENSE plus one bounded capacity retry,
and READ(10), one 512-byte sector at LBA 0. It verifies CBW/CSW transaction
identity, residue, direction, transfer length and successful status. No
WRITE command is expressible. DMA memory is private to the probed slot
and is not reused following a timeout. The slot is disabled after the
probe. No boot-sector bytes are printed.

This is **not USB filesystem support**, and a device detected here is
**not mounted**. Terminal `usb` reports detection and successful read-tests
separately; the Drivers settings page shows the same distinction.
The existing AHCI/NVMe mount/guarded writer behavior is unchanged.
Runtime USB filesystem reads require synchronous event arbitration with
the HID timer, timeout handling while the storage lock disables
interrupts, and a read-only block-device adapter. Hotplug, hubs, UAS,
superspeed, larger logical sectors and READ CAPACITY(16) are not yet
supported.

Host tests:
```
rustc --test --edition 2021 kernel/src/usb_mass.rs -o /tmp/flow-usb-mass-tests
/tmp/flow-usb-mass-tests
```

For emulator testing, boot a rebuilt Flow trial image as AHCI or NVMe,
use QEMU's `-snapshot`, and attach a separate disposable regular-file
USB disk (never a physical disk). Example extra devices:
```
-device qemu-xhci,id=xhci,p2=4,p3=0
-device usb-kbd,bus=xhci.0,port=1
-device usb-mouse,bus=xhci.0,port=2
-drive if=none,format=raw,readonly=on,file=/tmp/flow-usb-test-disk.img,id=usbstorage
-device usb-storage,bus=xhci.0,port=3,drive=usbstorage
```
Use `-serial file:...` to observe detection and the full read-probe
outcome. Check SHA-256 of the disposable disk before and after.

## Verified in QEMU 10.0.13

A rebuilt release kernel booted on q35/TCG (768 MiB RAM), with a
disposable 8 MiB USB disk (16,384 512-byte sectors) attached read-only.
The QEMU trace confirms INQUIRY succeeded, initial READ CAPACITY
reported CHECK CONDITION, REQUEST SENSE succeeded, the bounded capacity
retry succeeded, and actual asynchronous READ(10) fetched 512 bytes.
The guest reported one keyboard, one mouse, one USB storage detection
and one successful read probe, then reached the desktop:

```
USB BOT read-only probe passed: INQUIRY, READ CAPACITY(10), READ(10) LBA 0; sectors=16384 (not mounted)
USB xHCI running: ports=4 keyboards=1 mice=1 storage detected=1 read probe passed=1 (PS/2 still live)
```

The disposable USB disk SHA-256 was identical before and after:
`3f5e5e0c7cc120ab96d4bb78140325b64d465bf2c90e4d263423263b8567c7b2`.
Five host unit tests and the release kernel build also passed. Physical
hardware, runtime filesystem access, and writing were not tested or
claimed.
