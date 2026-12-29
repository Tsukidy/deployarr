#!/usr/bin/env python3
"""Makes qemu-ovmf.bin and qemu-seabios.bin, the SMBIOS tables of two QEMU VMs.

Each file holds the SMBIOS structure table, without an entry point, that QEMU
and the VM's firmware put in memory. The script boots each firmware with no
disk and no network, saves the VM's memory, and copies the table that the
SMBIOS entry point names.

Run it on Linux from any folder. It needs the qemu-system-x86, ovmf, and
seabios packages, and no KVM. The committed files come from Ubuntu 24.04's
QEMU 8.2.2, ovmf 2024.02-2ubuntu0.10, and seabios 1.16.3-2:

    python3 crates/deployarr-smbios/tests/data/make_qemu_tables.py

The values below are test values, and tests/smbios.rs checks for them.
"""

import struct
import subprocess
import tempfile
import time
from pathlib import Path

MEMORY = 256 * 1024 * 1024
BOOT_SECONDS = 25
DATA = Path(__file__).resolve().parent

COMMON = [
    "qemu-system-x86_64", "-accel", "tcg", "-cpu", "max", "-m", "256",
    "-nodefaults", "-display", "none", "-monitor", "stdio",
    "-uuid", "00112233-4455-6677-8899-aabbccddeeff",
    "-smbios", "type=1,serial=SYSTEM-1,sku=SKU-1",
    "-smbios", "type=2,manufacturer=Board Maker,product=Board-1,serial=BOARD-1",
    "-smbios", "type=3,serial=CHASSIS-1",
]
FIRMWARE = {
    "qemu-ovmf.bin": [
        "-machine", "q35",
        "-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd",
        "-drive", "if=pflash,format=raw,snapshot=on,file=/usr/share/OVMF/OVMF_VARS_4M.fd",
    ],
    "qemu-seabios.bin": ["-machine", "pc,smbios-entry-point-type=32"],
}


def table(memory):
    """Returns the table that the first valid entry point in `memory` names."""
    # DSP0134 3.7.0, tables 1 and 2. The checksum makes the bytes sum to 0.
    # OVMF makes both entry points, and their tables are the same.
    for anchor, length_at, table_at, layout in (
        (b"_SM_", 0x05, 0x16, "<HI"),
        (b"_SM3_", 0x06, 0x0C, "<IQ"),
    ):
        at = -1
        while (at := memory.find(anchor, at + 1)) >= 0:
            entry = memory[at : at + memory[at + length_at]]
            if at % 16 == 0 and len(entry) >= 24 and sum(entry) % 256 == 0:
                size, start = struct.unpack_from(layout, entry, table_at)
                return memory[start : start + size]
    raise SystemExit("no SMBIOS entry point in memory. Raise BOOT_SECONDS.")


for name, args in FIRMWARE.items():
    with tempfile.TemporaryDirectory() as folder:
        dump = Path(folder, "memory")
        with subprocess.Popen(
            COMMON + args, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True
        ) as qemu:
            time.sleep(BOOT_SECONDS)
            qemu.communicate(f'stop\npmemsave 0 {MEMORY} "{dump}"\nquit\n')
        (DATA / name).write_bytes(table(dump.read_bytes()))
