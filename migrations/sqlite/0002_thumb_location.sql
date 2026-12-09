-- SPDX-License-Identifier: MIT
-- Where each thumbnail lives: 'local' (DATA_DIR/thumbs) or 's3' (bucket).
-- Thumbnails made before this migration were always in the bucket.
ALTER TABLE files ADD COLUMN thumb_location VARCHAR(8);
UPDATE files SET thumb_location = 's3' WHERE thumb_key IS NOT NULL;
