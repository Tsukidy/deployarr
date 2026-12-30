-- The size of the Recovery partition that each OS image needs, in bytes: the
-- size of the image's `winre.wim` plus 250 MB. NULL when the image has no
-- `winre.wim`. An image that was imported before this column has NULL too,
-- until it is imported again.
ALTER TABLE os_images
    ADD COLUMN recovery_partition_size INTEGER CHECK (recovery_partition_size > 0);
