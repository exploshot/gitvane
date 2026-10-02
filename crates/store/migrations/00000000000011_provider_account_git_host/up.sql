UPDATE provider_account SET host = lower(host) WHERE host <> lower(host);

UPDATE provider_account
SET host = 'github.com'
WHERE provider_kind = 'github'
  AND deployment = 'cloud'
  AND host = 'api.github.com'
  AND NOT EXISTS (
      SELECT 1
      FROM provider_account AS taken
      WHERE taken.provider_kind = provider_account.provider_kind
        AND taken.host = 'github.com'
        AND taken.remote_account_id = provider_account.remote_account_id
  );
