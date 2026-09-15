-- see NGG-344: a stored host must equal what ProviderHost::parse produces, or
-- SQLite BINARY equality never finds the row the lookup asks for.
UPDATE provider_account
SET host = lower(host)
WHERE host <> lower(host)
  AND NOT EXISTS (
      SELECT 1
      FROM provider_account AS taken
      WHERE taken.provider_kind = provider_account.provider_kind
        AND taken.host = lower(provider_account.host)
        AND taken.remote_account_id = provider_account.remote_account_id
  );

UPDATE provider_account
SET host = substr(host, 1, length(host) - length(':443'))
WHERE length(host) > length(':443')
  AND host LIKE '%:443'
  AND NOT EXISTS (
      SELECT 1
      FROM provider_account AS taken
      WHERE taken.provider_kind = provider_account.provider_kind
        AND taken.host =
            substr(provider_account.host, 1, length(provider_account.host) - length(':443'))
        AND taken.remote_account_id = provider_account.remote_account_id
  );

UPDATE provider_account
SET host = substr(host, 1, length(host) - length('.'))
WHERE length(host) > length('.')
  AND host LIKE '%.'
  AND NOT EXISTS (
      SELECT 1
      FROM provider_account AS taken
      WHERE taken.provider_kind = provider_account.provider_kind
        AND taken.host =
            substr(provider_account.host, 1, length(provider_account.host) - length('.'))
        AND taken.remote_account_id = provider_account.remote_account_id
  );
