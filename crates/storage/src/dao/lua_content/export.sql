-- Pre-upgrade payload inventory. The deployment process holds the table lock.
SELECT COALESCE(jsonb_agg(jsonb_build_object(
    'namespace', namespace, 'version', version, 'schema_version', schema_version,
    'compiler_identity', compiler_identity, 'fingerprint', encode(fingerprint, 'hex'),
    'registration', encode(registration, 'hex'), 'source', encode(source, 'hex'),
    'data', encode(data, 'hex')) ORDER BY namespace, version), '[]'::jsonb)
FROM game.lua_content_versions;
