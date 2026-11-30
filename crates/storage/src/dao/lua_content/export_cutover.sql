-- Only sent after every row and file authenticates and the locked inventory repeats.
ALTER TABLE game.lua_content_versions DROP COLUMN registration,
    DROP COLUMN source, DROP COLUMN data;
COMMIT;
