use super::*;

const MAX_CACHED_PAGE_BYTES: usize = 2 * 1024 * 1024;
const POISONED_PAGE_CACHE: &str = "provider page cache is unavailable";
const VALIDATOR_ON_CONTINUED_PAGE: &str =
    "a conditional validator applies only to the first provider page";
const UNAVAILABLE_CONDITIONAL_ENDPOINT: &str =
    "the provider endpoint answered a conditional request as unavailable";
const STALE_PAGE: &str = "provider returned an unchanged page without a cached response";
const GITHUB_LIST_FIELDS: [&str; 4] = ["check_runs", "jobs", "workflow_runs", "items"];
const FORGEJO_LIST_FIELDS: [&str; 1] = ["data"];
const SINGLE_ROW_PAGE: &str = "1";
const NON_SEQUENTIAL_PROVIDER_PAGE: &str = "pagination link skipped a provider page";
const STALE_NOT_MODIFIED: &str =
    "the provider answered not-modified for a validator that is no longer cached";

impl ApiClient {
    pub fn with_validators(self, records: &[ConditionalValidatorRecord]) -> Result<Self> {
        self.validators.seed(&self.scope().id(), records)?;
        Ok(self)
    }

    pub fn validator_records(&self) -> Result<Vec<ConditionalValidatorRecord>> {
        self.validators.records(&self.scope().id())
    }

    pub fn commit_validators(&self, pending: &[ValidatorCapture]) -> Result<()> {
        self.validators.commit(&self.scope().id(), pending)
    }

    pub async fn conditional_get(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
    ) -> Result<ConditionalOutcome> {
        let url = self.credential.origin().resolve(segments, query)?;
        let key = RequestKey::for_url(&url)?;
        let sent = self.validators.lookup(&key)?;
        let exchange = self.conditional_exchange(&url, &key, sent.as_ref(), true).await?;
        let (response, poll_interval) = match exchange {
            ConditionalExchange::Unavailable(_) => return Ok(ConditionalOutcome::Unavailable),
            ConditionalExchange::NotModified { poll_interval, .. } => {
                return Ok(ConditionalOutcome::NotModified { poll_interval });
            }
            ConditionalExchange::Modified { response, poll_interval } => (response, poll_interval),
        };
        let rate_limit = RateLimit::from_headers(&response.headers)?;
        let value = self.decode_response(&response, &url, Method::GET.as_str())?;
        let validator = ValidatorCache::capture(
            &self.scope().id(),
            &key,
            &response.headers,
            self.clock.unix_seconds()?,
        )?;
        Ok(ConditionalOutcome::Modified { value, poll_interval, rate_limit, validator })
    }

    pub async fn conditional_fetch(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<Value>> {
        let url = self.credential.origin().resolve(segments, query)?;
        self.supplied_exchange(&url, validator)
            .await?
            .try_map(|response| self.decode_response(&response, &url, Method::GET.as_str()))
    }

    pub async fn conditional_page(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        mut cursor: PageCursor,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<Page<Value>>> {
        if validator.is_some() && cursor != PageCursor::First {
            return Err(invalid(VALIDATOR_ON_CONTINUED_PAGE));
        }
        let first = cursor == PageCursor::First;
        let sweep = cursor.take_sweep();
        let (endpoint, url, visited_pages) = self.page_url(segments, query, cursor, None)?;
        if validator.is_none() && self.is_github_file_route(segments) {
            let page = self
                .revalidated_page(
                    &endpoint,
                    &url,
                    visited_pages,
                    crate::github::check_changed_file,
                    &self.file_pages,
                )
                .await?;
            return Ok(ConditionalFetch::Fresh { value: page, validator: None, server_at: None });
        }
        let key = RequestKey::for_url(&url)?;
        if let Some(validator) = validator
            && let Some(set) = self.list_pages.complete(&key, validator)?
            && let Some(unchanged) = self.unchanged_list(&set.pages).await?
        {
            return Ok(unchanged);
        }
        let fetched = self.supplied_exchange(&url, validator).await?.try_map(|response| {
            self.page_from_response(&endpoint, &url, &response, None, visited_pages)
        })?;
        Ok(match fetched {
            ConditionalFetch::Fresh { mut value, validator, server_at } => {
                let full = self.is_full_page(value.items.len());
                let validator = if first {
                    match (validator, &value.next) {
                        (Some(etag), Some(next)) => {
                            let now = self.clock.unix_seconds()?;
                            Some(self.list_pages.begin(&key, &url, etag, next, now)?)
                        }
                        (validator, None) => validator.filter(|_| !full),
                        (None, Some(_)) => None,
                    }
                } else {
                    if let Some(sweep) = &sweep {
                        let next = value.next.as_ref();
                        self.list_pages.extend(sweep, &url, validator.clone(), next, full)?;
                    }
                    validator.filter(|_| value.next.is_none())
                };
                let carried = if first { validator.as_deref() } else { sweep.as_deref() };
                if let (Some(next), Some(carried)) = (value.next.as_mut(), carried) {
                    next.set_fragment(Some(carried.trim_matches('"')));
                }
                ConditionalFetch::Fresh { value, validator, server_at }
            }
            not_modified => not_modified,
        })
    }

    async fn unchanged_list(
        &self,
        pages: &[(Url, String)],
    ) -> Result<Option<ConditionalFetch<Page<Value>>>> {
        let mut latest = None;
        for (url, etag) in pages {
            match self.supplied_exchange(url, Some(etag)).await? {
                ConditionalFetch::NotModified { server_at } => latest = server_at,
                ConditionalFetch::Fresh { .. } => return Ok(None),
            }
        }
        Ok(Some(ConditionalFetch::NotModified { server_at: latest }))
    }

    async fn supplied_exchange(
        &self,
        url: &Url,
        validator: Option<&str>,
    ) -> Result<ConditionalFetch<HttpResponse>> {
        let key = RequestKey::for_url(url)?;
        let sent = validator.map(CachedValidator::from_etag).transpose()?;
        match self.conditional_exchange(url, &key, sent.as_ref(), false).await? {
            ConditionalExchange::NotModified { server_at, .. } => {
                Ok(ConditionalFetch::NotModified { server_at })
            }
            ConditionalExchange::Unavailable(response) => {
                self.check_status(url, &response)?;
                Err(invalid(UNAVAILABLE_CONDITIONAL_ENDPOINT))
            }
            ConditionalExchange::Modified { response, .. } => {
                self.check_status(url, &response)?;
                let captured = ValidatorCache::capture(
                    &self.scope().id(),
                    &key,
                    &response.headers,
                    self.clock.unix_seconds()?,
                )?;
                let validator =
                    captured.stored().and_then(|record| record.etag()).map(str::to_owned);
                let server_at = headers::server_date_seconds(&response.headers)?;
                Ok(ConditionalFetch::Fresh { value: response, validator, server_at })
            }
        }
    }

    async fn conditional_exchange(
        &self,
        url: &Url,
        key: &RequestKey,
        sent: Option<&CachedValidator>,
        cached: bool,
    ) -> Result<ConditionalExchange> {
        let conditional_headers = match sent {
            Some(validator) => validator.request_headers()?,
            None => HeaderMap::new(),
        };
        let response = match self.probe_response(url, &conditional_headers, sent.is_some()).await? {
            Probe::Unavailable(response) => {
                return Ok(ConditionalExchange::Unavailable(response));
            }
            Probe::Answered(response) => response,
        };
        let poll_interval = read_poll_interval(&response.headers)?;
        if let (StatusCode::NOT_MODIFIED, Some(validator)) = (response.status, sent) {
            if cached && !self.validators.holds(key, validator)? {
                return Err(invalid(STALE_NOT_MODIFIED));
            }
            let server_at = headers::server_date_seconds(&response.headers)?;
            return Ok(ConditionalExchange::NotModified { poll_interval, server_at });
        }
        Ok(ConditionalExchange::Modified { response, poll_interval })
    }

    pub async fn fingerprint_get(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        fingerprint: ProbeFingerprint,
    ) -> Result<ConditionalOutcome> {
        let url = self.credential.origin().resolve(segments, query)?;
        let key = RequestKey::for_url(&url)?;
        let Probe::Answered(response) = self.probe_response(&url, &HeaderMap::new(), false).await?
        else {
            return Ok(ConditionalOutcome::Unavailable);
        };
        let poll_interval = read_poll_interval(&response.headers)?;
        let rate_limit = RateLimit::from_headers(&response.headers)?;
        let value = self.decode_response(&response, &url, Method::GET.as_str())?;
        let observed = fingerprint(&value, &response.headers)?;
        if let Some(current) = &observed
            && self.validators.holds_fingerprint(&key, &quoted_fingerprint(current))?
        {
            return Ok(ConditionalOutcome::NotModified { poll_interval });
        }
        let validator = ValidatorCache::capture_fingerprint(
            &self.scope().id(),
            &key,
            observed,
            self.clock.unix_seconds()?,
        )?;
        Ok(ConditionalOutcome::Modified { value, poll_interval, rate_limit, validator })
    }

    async fn probe_response(
        &self,
        url: &Url,
        conditional_headers: &HeaderMap,
        validator_sent: bool,
    ) -> Result<Probe> {
        let response = self
            .attempt_response(
                Method::GET,
                url.clone(),
                None,
                conditional_headers,
                BodyExpectation::Json,
            )
            .await?;
        match classify_conditional_response(
            response.status,
            &response.headers,
            &response.body,
            validator_sent,
            BodyExpectation::Json,
        ) {
            None => Ok(Probe::Answered(response)),
            Some(ConnectionFailure::Authorization) => Ok(Probe::Unavailable(response)),
            Some(_) if endpoint_absent(response.status) => Ok(Probe::Unavailable(response)),
            Some(failure) => Err(self.failure_error(self.call(None), url, &response, failure)),
        }
    }
}

impl ApiClient {
    pub(crate) async fn listed_total(&self, segments: &[&str]) -> Result<Option<u64>> {
        let query = [(FORGEJO_PAGE_SIZE_PARAMETER, SINGLE_ROW_PAGE.to_owned())];
        let url = self.credential.origin().resolve(segments, &query)?;
        let response = self.request(Method::GET, url.clone(), None).await?;
        self.check_status(&url, &response)?;
        total_count(&response.headers)
    }

    pub async fn page(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        mut cursor: PageCursor,
    ) -> Result<Page<Value>> {
        let sweep = cursor.take_sweep();
        let (endpoint, url, visited_pages) = self.page_url(segments, query, cursor, None)?;
        if self.is_github_file_route(segments) {
            return self
                .revalidated_page(
                    &endpoint,
                    &url,
                    visited_pages,
                    crate::github::check_changed_file,
                    &self.file_pages,
                )
                .await;
        }
        let response = self.request(Method::GET, url.clone(), None).await?;
        let mut page = self.page_from_response(&endpoint, &url, &response, None, visited_pages)?;
        if let Some(sweep) = sweep {
            self.list_pages.extend(
                &sweep,
                &url,
                reading_value(read_etag(&response.headers)),
                page.next.as_ref(),
                self.is_full_page(page.items.len()),
            )?;
            if let Some(next) = page.next.as_mut() {
                next.set_fragment(Some(&sweep));
            }
        }
        Ok(page)
    }

    pub(crate) async fn collect_pages(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        max_pages: usize,
        limit_error: impl FnOnce() -> Error,
    ) -> Result<Vec<Value>> {
        let mut cursor = PageCursor::First;
        let mut items = Vec::new();
        for _ in 0..max_pages {
            let page = self.page(segments, query, cursor).await?;
            let next = page.cursor();
            items.extend(page.items);
            match next {
                Some(next) => cursor = next,
                None => return Ok(items),
            }
        }
        Err(limit_error())
    }

    pub(crate) async fn numbered_page(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        page: u32,
    ) -> Result<Page<Value>> {
        let endpoint = self.credential.origin().resolve(segments, query)?;
        let cursor = if page == FIRST_PROVIDER_PAGE_NUMBER {
            PageCursor::First
        } else {
            PageCursor::Next(numbered_page_url(&endpoint, page))
        };
        self.page(segments, query, cursor).await
    }

    pub(crate) async fn detail_page(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        cursor: PageCursor,
    ) -> Result<Page<Value>> {
        let (endpoint, url, visited_pages) = self.page_url(segments, query, cursor, None)?;
        self.revalidated_page(&endpoint, &url, visited_pages, |_| Ok(()), &self.detail_pages).await
    }

    fn is_github_file_route(&self, segments: &[&str]) -> bool {
        self.scope().instance().kind() == ProviderKind::GitHub
            && matches!(
                segments,
                ["repos", _, _, "pulls", _, "files"] | ["repositories", _, "pulls", _, "files"]
            )
    }

    async fn revalidated_page(
        &self,
        endpoint: &Url,
        url: &Url,
        visited_pages: BTreeSet<u32>,
        accept: fn(&Value) -> Result<()>,
        cache: &PageCache,
    ) -> Result<Page<Value>> {
        let key = RequestKey::for_url(url)?;
        let cached =
            cache.lock().map_err(|_| invalid(POISONED_PAGE_CACHE))?.get(key.as_str()).cloned();
        let conditional = match &cached {
            Some(page) => page.validator.request_headers()?,
            None => HeaderMap::new(),
        };
        let fetched = self
            .attempt_response(Method::GET, url.clone(), None, &conditional, BodyExpectation::Json)
            .await?;
        if fetched.status == StatusCode::NOT_MODIFIED {
            let mut response =
                cached.map(|page| page.response).ok_or_else(|| invalid(STALE_PAGE))?;
            for name in RATE_LIMIT_LIMIT_HEADERS
                .into_iter()
                .chain(RATE_LIMIT_REMAINING_HEADERS)
                .chain(RATE_LIMIT_RESET_HEADERS)
                .chain([RATE_LIMIT_RESOURCE_HEADER, RETRY_AFTER_HEADER])
            {
                response.headers.remove(name);
                for value in fetched.headers.get_all(name).iter() {
                    response.headers.append(name, value.clone());
                }
            }
            return self.page_from_response(endpoint, url, &response, None, visited_pages);
        }
        let response = fetched;
        let page = self.page_from_response(endpoint, url, &response, None, visited_pages)?;
        for item in &page.items {
            accept(item)?;
        }
        if response.status.is_success() {
            let may_gain_a_successor = page.next.is_none() && self.is_full_page(page.items.len());
            let validator = if response.body.len() <= MAX_CACHED_PAGE_BYTES && !may_gain_a_successor
            {
                CachedValidator::from_headers(&response.headers, self.clock.unix_seconds()?)
            } else {
                None
            };
            let mut pages = cache.lock().map_err(|_| invalid(POISONED_PAGE_CACHE))?;
            match validator {
                Some(validator) => {
                    pages.insert(key.as_str(), CachedPage { validator, response: response.clone() })
                }
                None => {
                    pages.remove(key.as_str());
                }
            }
        }
        Ok(page)
    }

    pub async fn guarded_page(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        cursor: PageCursor,
    ) -> Result<GuardedPage> {
        let (endpoint, url, visited_pages) = self.page_url(segments, query, cursor, None)?;
        let response = self.request(Method::GET, url.clone(), None).await?;
        if endpoint_absent(response.status) {
            return Ok(GuardedPage::EndpointUnavailable);
        }
        if classify_response(response.status, &response.headers, &response.body)
            == Some(ConnectionFailure::Authorization)
        {
            return Ok(GuardedPage::Unauthorized);
        }
        Ok(GuardedPage::Available(self.page_from_response(
            &endpoint,
            &url,
            &response,
            None,
            visited_pages,
        )?))
    }

    fn is_full_page(&self, items: usize) -> bool {
        let page_size = match self.scope().instance().kind() {
            ProviderKind::GitHub | ProviderKind::GitLab => DEFAULT_PAGE_SIZE,
            ProviderKind::Forgejo => FORGEJO_PAGE_SIZE,
        };
        items >= page_size as usize
    }

    pub(crate) fn page_query(&self) -> Vec<(&'static str, String)> {
        match self.scope().instance().kind() {
            ProviderKind::GitHub | ProviderKind::GitLab => crate::github::page_query(),
            ProviderKind::Forgejo => {
                vec![(FORGEJO_PAGE_SIZE_PARAMETER, FORGEJO_PAGE_SIZE.to_string())]
            }
        }
    }

    pub(super) fn page_url(
        &self,
        segments: &[&str],
        query: &[(&str, String)],
        cursor: PageCursor,
        alternate_path: Option<&str>,
    ) -> Result<(Url, Url, BTreeSet<u32>)> {
        let endpoint = self.credential.origin().resolve(segments, query)?;
        let (url, visited_pages) = match cursor {
            PageCursor::First => (endpoint.clone(), BTreeSet::new()),
            PageCursor::Next(url) => {
                self.credential.origin().accept(&url)?;
                validate_page_url(&endpoint, &url, alternate_path)?;
                (url, BTreeSet::new())
            }
            PageCursor::Walk { url, visited_pages } => {
                self.credential.origin().accept(&url)?;
                validate_page_url(&endpoint, &url, alternate_path)?;
                if visited_pages.contains(&page_number(&url)?) {
                    return Err(invalid("pagination cursor repeated a provider page"));
                }
                (url, visited_pages)
            }
        };
        Ok((endpoint, url, visited_pages))
    }

    pub(super) fn page_from_response(
        &self,
        endpoint: &Url,
        url: &Url,
        response: &HttpResponse,
        alternate_path: Option<&str>,
        mut visited_pages: BTreeSet<u32>,
    ) -> Result<Page<Value>> {
        self.check_status(url, response)?;
        let current_page = page_number(url)?;
        visited_pages.insert(current_page);
        let linked = next_page(&response.headers, self.credential.origin())?
            .map(|link| self.following_url(endpoint, link, alternate_path))
            .transpose()?;
        if let Some(next) = &linked {
            let next_page = page_number(next)?;
            if next_page <= current_page || visited_pages.contains(&next_page) {
                return Err(Error::ProviderPageRepeated);
            }
            if next_page != current_page + 1 {
                return Err(invalid(NON_SEQUENTIAL_PROVIDER_PAGE));
            }
        }
        let value = self.decode_response(response, url, Method::GET.as_str())?;
        let kind = self.scope().instance().kind();
        let fields: &[&str] = match kind {
            ProviderKind::GitHub => &GITHUB_LIST_FIELDS,
            ProviderKind::Forgejo => &FORGEJO_LIST_FIELDS,
            ProviderKind::GitLab => &[],
        };
        let listed = fields.iter().find(|field| value.get(**field).is_some());
        let mut items = match listed {
            Some(field) => crate::wire::list(&value, field)?.clone(),
            None => crate::wire::root_list(&value, "items")?.clone(),
        };
        let counted = linked.is_none()
            && kind == ProviderKind::Forgejo
            && continues_by_count(&response.headers, url.path(), current_page, items.len())?;
        let next =
            if counted { Some(numbered_page_url(endpoint, current_page + 1)) } else { linked };
        if kind == ProviderKind::Forgejo {
            items.retain(|item| !item.is_null());
        }
        Ok(Page {
            items,
            next,
            rate_limit: RateLimit::from_headers(&response.headers)?,
            visited_pages,
        })
    }

    fn following_url(
        &self,
        endpoint: &Url,
        link: Url,
        alternate_path: Option<&str>,
    ) -> Result<Url> {
        let echoes_defaults = self.scope().instance().kind() == ProviderKind::GitLab;
        if echoes_defaults && !keeps_page_filters(endpoint, &link) {
            validate_page_path(endpoint, &link, alternate_path)?;
            return Ok(numbered_page_url(endpoint, page_number(&link)?));
        }
        validate_page_url(endpoint, &link, alternate_path)?;
        Ok(link)
    }
}

pub(crate) const PROVIDER_CURSOR_PARAMETER: &str = "after";
pub(crate) const MAX_PROVIDER_CURSOR_TOKEN_BYTES: usize = 512;

fn numbered_page_url(endpoint: &Url, page: u32) -> Url {
    let mut url = endpoint.clone();
    url.query_pairs_mut().append_pair(PAGE_PARAMETER, &page.to_string());
    url
}

fn validate_page_path(endpoint: &Url, candidate: &Url, alternate_path: Option<&str>) -> Result<()> {
    if candidate.path() != endpoint.path() && Some(candidate.path()) != alternate_path {
        return Err(invalid("pagination cursor changed the provider endpoint"));
    }
    Ok(())
}

fn keeps_page_filters(endpoint: &Url, candidate: &Url) -> bool {
    let mut fixed: Vec<_> = endpoint.query_pairs().collect();
    fixed.sort();
    let mut actual: Vec<_> = candidate
        .query_pairs()
        .filter(|(key, _)| key != PAGE_PARAMETER && key != PROVIDER_CURSOR_PARAMETER)
        .collect();
    actual.sort();
    actual == fixed
}

fn validate_page_url(endpoint: &Url, candidate: &Url, alternate_path: Option<&str>) -> Result<()> {
    validate_page_path(endpoint, candidate, alternate_path)?;
    page_number(candidate)?;
    provider_cursor_token(candidate)?;
    if !keeps_page_filters(endpoint, candidate) {
        return Err(invalid("pagination cursor changed the provider query filters"));
    }
    Ok(())
}

fn provider_cursor_token(url: &Url) -> Result<()> {
    let mut tokens = url.query_pairs().filter(|(key, _)| key == PROVIDER_CURSOR_PARAMETER);
    match (tokens.next(), tokens.next()) {
        (None, _) => Ok(()),
        (Some((_, token)), None)
            if !token.is_empty() && token.len() <= MAX_PROVIDER_CURSOR_TOKEN_BYTES =>
        {
            Ok(())
        }
        _ => Err(invalid("pagination cursor has an invalid token")),
    }
}

fn page_number(url: &Url) -> Result<u32> {
    let mut page = None;
    for (key, value) in url.query_pairs() {
        if key == PAGE_PARAMETER {
            if page.is_some() {
                return Err(invalid("pagination cursor has an invalid page"));
            }
            let parsed = value
                .parse::<u32>()
                .map_err(|_| invalid("pagination cursor has an invalid page"))?;
            if parsed == 0 || parsed > MAX_PROVIDER_PAGE_NUMBER {
                return Err(invalid("pagination cursor has an invalid page"));
            }
            page = Some(parsed);
        }
    }
    match page {
        Some(page) => Ok(page),
        None => Ok(FIRST_PROVIDER_PAGE_NUMBER),
    }
}
