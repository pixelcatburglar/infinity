-- Stop all old server writers before beginning the explicit deployment cutover.
BEGIN;
LOCK TABLE game.lua_content_versions IN ACCESS EXCLUSIVE MODE;
