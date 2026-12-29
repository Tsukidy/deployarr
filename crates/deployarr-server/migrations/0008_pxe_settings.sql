-- The PXE settings, in at most one row. A server whose admin never changed
-- them has no row, and uses `PxeSettings::default()`. `interfaces` is the JSON
-- array of the chosen interfaces' MAC addresses, each written as `MacAddress`
-- writes it. `PxeSettings` holds the range of each number.
CREATE TABLE pxe_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    interfaces TEXT NOT NULL,
    skip_port_67 INTEGER NOT NULL CHECK (skip_port_67 IN (0, 1)),
    uefi_boot_manager TEXT NOT NULL CHECK (uefi_boot_manager IN ('signed_2023', 'signed_2011')),
    bcd_block_size INTEGER NOT NULL,
    bcd_window_size INTEGER NOT NULL,
    tftp_retransmit_secs INTEGER NOT NULL,
    tftp_retries INTEGER NOT NULL
) STRICT;
