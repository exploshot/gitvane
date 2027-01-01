use super::*;

impl GraphPageStore {
    pub fn detached_desktop_graph_store(&self, request: &GraphPageRequest) -> Result<Self, Error> {
        if self.portable {
            return Self::new_portable(self.limits.clone());
        }
        let mut worker = Self::new(self.limits.clone())?;
        if let Some(cursor) = &request.cursor {
            let session = self.desktop_sessions.get(&cursor.snapshot_id).ok_or_else(|| {
                rejected(cursor, "graph snapshot expired or unknown; reload history")
            })?;
            let (index, _) = cursor
                .position
                .split_once(CURSOR_SEPARATOR)
                .ok_or_else(|| rejected(cursor, "malformed graph position"))?;
            let index = usize::from_str_radix(index, 16)
                .map_err(|_| rejected(cursor, "malformed graph position"))?;
            let position = session
                .positions
                .get(&index)
                .ok_or_else(|| rejected(cursor, "graph position expired or unknown"))?
                .clone();
            let position_bytes = encoded_size(&position)?;
            worker.desktop_sessions.insert(
                cursor.snapshot_id.clone(),
                DesktopGraphSession {
                    snapshot: session.snapshot.clone(),
                    filter: session.filter.clone(),
                    pinned_sha: session.pinned_sha.clone(),
                    inserted: session.inserted,
                    key: session.key,
                    positions: HashMap::from([(index, position)]),
                    position_order: VecDeque::from([index]),
                    position_bytes,
                    reference_bytes: session.reference_bytes,
                },
            );
        }
        Ok(worker)
    }

    pub fn publish_desktop_graph_page(
        &mut self,
        mut worker: Self,
        request: &GraphPageRequest,
        page: &GraphPage,
    ) -> Result<(), Error> {
        if self.portable {
            return Ok(());
        }
        let worker_session = worker
            .desktop_sessions
            .remove(&page.snapshot_id)
            .ok_or_else(|| invalid("graph session disappeared"))?;
        if let Some(session) = self.desktop_sessions.get_mut(&page.snapshot_id) {
            if let Some(cursor) = &page.next_cursor {
                let (index, _) = cursor
                    .position
                    .split_once(CURSOR_SEPARATOR)
                    .ok_or_else(|| invalid("malformed graph position"))?;
                let index = usize::from_str_radix(index, 16)
                    .map_err(|_| invalid("malformed graph position"))?;
                let position = worker_session
                    .positions
                    .get(&index)
                    .ok_or_else(|| invalid("graph position disappeared"))?
                    .clone();
                Self::store_desktop_position(&self.limits, session, index, position)?;
            }
        } else {
            if let Some(cursor) = &request.cursor {
                return Err(rejected(cursor, "graph snapshot expired or unknown; reload history"));
            }
            if self.desktop_sessions.len() >= self.limits.max_sessions {
                let oldest = self
                    .desktop_sessions
                    .iter()
                    .min_by_key(|(_, session)| session.inserted)
                    .map(|(key, _)| key.clone())
                    .ok_or_else(|| invalid("graph store cannot fit session"))?;
                self.desktop_sessions.remove(&oldest);
            }
            self.desktop_sessions.insert(page.snapshot_id.clone(), worker_session);
        }
        Ok(())
    }

    fn store_desktop_position(
        limits: &GraphPageLimits,
        session: &mut DesktopGraphSession,
        index: usize,
        position: StreamedLogPosition,
    ) -> Result<(), Error> {
        if session.positions.contains_key(&index) {
            return Ok(());
        }
        let bytes = encoded_size(&position)?;
        let budget = limits.max_session_bytes.min(limits.max_store_bytes / limits.max_sessions);
        if session.reference_bytes > budget || bytes > budget - session.reference_bytes {
            return Err(invalid("graph cursor exceeds the session byte budget"));
        }
        while session.position_bytes > budget - session.reference_bytes - bytes {
            let oldest = session
                .position_order
                .pop_front()
                .ok_or_else(|| invalid("graph cursor budget is inconsistent"))?;
            let expired = session
                .positions
                .remove(&oldest)
                .ok_or_else(|| invalid("graph cursor index is inconsistent"))?;
            session.position_bytes -= encoded_size(&expired)?;
        }
        session.positions.insert(index, position);
        session.position_order.push_back(index);
        session.position_bytes += bytes;
        Ok(())
    }

    fn portable_graph_page<F>(
        &mut self,
        repo_path: &str,
        request: &GraphPageRequest,
        mut checkpoint: F,
    ) -> Result<GraphPage, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        if request.cursor.is_some() {
            checkpoint()?;
            return self.page(repo_path, request);
        }
        let session = GraphPageSession::capture_for_page_pinned(
            repo_path,
            self.limits.clone(),
            request.limit,
            request.seed_filter.as_ref(),
            request.pinned_sha.as_deref(),
            checkpoint,
        )?;
        self.insert(session, request.limit)
    }

    pub fn desktop_graph_refs_page(
        &self,
        repo_path: &str,
        request: &GraphRefsPageRequest,
    ) -> Result<GraphRefsPage, Error> {
        let session = self
            .desktop_sessions
            .get(&request.snapshot_id)
            .ok_or_else(|| invalid("graph snapshot expired or unknown; reload history"))?;
        if Instant::now().duration_since(session.inserted) >= self.limits.max_age {
            return Err(invalid("graph snapshot expired or unknown; reload history"));
        }
        let repo = open_repository(repo_path)?;
        if repo.path().canonicalize().map_err(git_log_failure)?
            != std::path::Path::new(session.snapshot.repository_id())
                .canonicalize()
                .map_err(git_log_failure)?
        {
            return Err(invalid("graph snapshot belongs to another repository"));
        }
        let refs = session.snapshot.graph_refs();
        let total = refs.len();
        let offset = usize::try_from(request.offset)
            .map_err(|_| invalid("graph reference offset is invalid"))?;
        if offset > refs.len() {
            return Err(invalid("graph reference offset is invalid"));
        }
        let mut page = GraphRefsPage {
            snapshot_id: request.snapshot_id.clone(),
            refs: Vec::new(),
            total_refs: u32::try_from(total)
                .map_err(|_| invalid("graph reference count overflow"))?,
            next_offset: Some(u32::MAX),
        };
        let mut bytes = encoded_size(&page)?;
        for reference in refs.into_iter().skip(offset) {
            let reference_bytes = encoded_size(&reference)? + usize::from(!page.refs.is_empty());
            if bytes + reference_bytes > self.limits.max_response_bytes {
                if page.refs.is_empty() {
                    return Err(invalid("graph reference exceeds the response byte budget"));
                }
                break;
            }
            bytes += reference_bytes;
            page.refs.push(reference);
        }
        let next = offset
            .checked_add(page.refs.len())
            .ok_or_else(|| invalid("graph reference offset overflow"))?;
        page.next_offset = if next < total {
            Some(u32::try_from(next).map_err(|_| invalid("graph reference offset overflow"))?)
        } else {
            None
        };
        if encoded_size(&page)? > self.limits.max_response_bytes {
            return Err(invalid("graph references exceed the response byte budget"));
        }
        Ok(page)
    }

    pub fn desktop_graph_page<F>(
        &mut self,
        repo_path: &str,
        request: &GraphPageRequest,
        mut checkpoint: F,
    ) -> Result<GraphPage, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        self.validate_limit(request.limit)?;
        if self.portable {
            return self.portable_graph_page(repo_path, request, checkpoint);
        }
        checkpoint()?;
        let now = Instant::now();
        self.desktop_sessions
            .retain(|_, session| now.duration_since(session.inserted) < self.limits.max_age);
        let (id, session, position) = if let Some(cursor) = &request.cursor {
            let session = self.desktop_sessions.get(&cursor.snapshot_id).ok_or_else(|| {
                rejected(cursor, "graph snapshot expired or unknown; reload history")
            })?;
            if session.filter != request.seed_filter || session.pinned_sha != request.pinned_sha {
                return Err(rejected(cursor, "graph cursor belongs to another selection"));
            }
            let repo = open_repository(repo_path)?;
            if repo.path().canonicalize().map_err(git_log_failure)?
                != std::path::Path::new(session.snapshot.repository_id())
                    .canonicalize()
                    .map_err(git_log_failure)?
            {
                return Err(rejected(cursor, "graph snapshot belongs to another repository"));
            }
            let (index, checksum) = cursor
                .position
                .split_once(CURSOR_SEPARATOR)
                .ok_or_else(|| rejected(cursor, "malformed graph position"))?;
            let index = usize::from_str_radix(index, 16)
                .map_err(|_| rejected(cursor, "malformed graph position"))?;
            if cursor.position != portable_position_token(&cursor.snapshot_id, index, &session.key)
                || checksum.len() != STREAMED_CURSOR_MAC_BYTES * 2
            {
                return Err(rejected(cursor, "graph position is invalid for this snapshot"));
            }
            let position = session
                .positions
                .get(&index)
                .ok_or_else(|| rejected(cursor, "graph position expired or unknown"))?
                .clone();
            if position.index >= self.limits.max_nodes {
                return Err(rejected(cursor, "graph position is invalid for this snapshot"));
            }
            (cursor.snapshot_id.clone(), session, position)
        } else {
            let snapshot =
                capture_commit_graph_refs_filtered(repo_path, request.seed_filter.as_ref())?;
            if snapshot.tips().len() > MAX_SEED_TIPS {
                return Err(invalid("repository exceeds the graph reference budget"));
            }
            let reference_bytes = snapshot.repository_id().len()
                + snapshot
                    .tips()
                    .iter()
                    .map(|tip| {
                        tip.name().len()
                            + tip.target_oid().len()
                            + std::mem::size_of::<crate::CommitGraphSeedTip>()
                    })
                    .sum::<usize>();
            if reference_bytes > self.limits.max_session_bytes {
                return Err(invalid("graph references exceed the session byte budget"));
            }
            let mut key = [0; STREAMED_CURSOR_KEY_BYTES];
            getrandom::fill(&mut key).map_err(git_log_failure)?;
            let id = key[..SNAPSHOT_TOKEN_LENGTH / 2]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            if let Some(pinned_sha) = request.pinned_sha.as_deref() {
                crate::validation::parse_oid(pinned_sha)
                    .map_err(|_| invalid("pinned commit is not an object id"))?;
            }
            let session = DesktopGraphSession {
                snapshot,
                filter: request.seed_filter.clone(),
                pinned_sha: request.pinned_sha.clone(),
                inserted: now,
                key,
                positions: HashMap::new(),
                position_order: VecDeque::new(),
                position_bytes: 0,
                reference_bytes,
            };
            let position = StreamedLogPosition {
                index: 0,
                seed_filter: request.seed_filter.clone(),
                positive_refs: Vec::new(),
                lanes: Vec::new(),
                text_graph: TextGraphState::default(),
                medium_text_graph: TextGraphState::default(),
                next_graph_commit: None,
                walk: None,
            };
            if self.desktop_sessions.len() >= self.limits.max_sessions {
                let oldest = self
                    .desktop_sessions
                    .iter()
                    .min_by_key(|(_, session)| session.inserted)
                    .map(|(key, _)| key.clone())
                    .ok_or_else(|| invalid("graph store cannot fit session"))?;
                self.desktop_sessions.remove(&oldest);
            }
            self.desktop_sessions.insert(id.clone(), session);
            let session = self
                .desktop_sessions
                .get(&id)
                .ok_or_else(|| invalid("graph session disappeared"))?;
            (id, session, position)
        };
        let repo = open_captured_repository(session.snapshot.repository_id(), PAGE_OPERATION)?;
        let starts = session
            .snapshot
            .tips()
            .iter()
            .map(|tip| tip.target_oid().to_owned())
            .collect::<Vec<_>>();
        if starts.is_empty() {
            return Ok(GraphPage {
                snapshot_id: id,
                refs: Vec::new(),
                nodes: Vec::new(),
                layout: Vec::new(),
                opening_rails: Vec::new(),
                open_lanes: Default::default(),
                marks: Default::default(),
                next_cursor: None,
                has_more: false,
                truncation: None,
            });
        }
        let walk = LogWalk {
            repo: &repo,
            snapshot_id: &id,
            starts: &starts,
            hidden: &[],
            filter: &LogFilter::default(),
            graph: true,
        };
        let remaining = self.limits.max_nodes - position.index;
        let limit = request.limit.min(remaining as u32);
        let empty_page = GraphPage {
            snapshot_id: id.clone(),
            refs: Vec::new(),
            nodes: Vec::new(),
            layout: Vec::new(),
            opening_rails: Vec::new(),
            open_lanes: Default::default(),
            marks: Default::default(),
            next_cursor: Some(GraphCursor {
                snapshot_id: id.clone(),
                position: portable_position_token(&id, self.limits.max_nodes, &session.key),
            }),
            has_more: true,
            truncation: Some(GraphTruncation::ResponseSizeBudgetExhausted),
        };
        let response_envelope_bytes = (encoded_size(&empty_page)?
            - encoded_size(&empty_page.opening_rails)?)
        .max(RESPONSE_ENVELOPE_BYTES);
        if response_envelope_bytes >= self.limits.max_response_bytes {
            return Err(invalid("graph references exceed the response byte budget"));
        }
        let body = self.streamed_page_body(
            &walk,
            &session.snapshot,
            &position,
            limit,
            StreamedPageFrame {
                pinned_sha: session.pinned_sha.as_deref(),
                response_envelope_bytes,
                response_bytes: self.limits.max_response_bytes,
            },
            &mut checkpoint,
        )?;
        let next_index = position
            .index
            .checked_add(body.nodes.len())
            .ok_or_else(|| invalid("graph cursor overflow"))?;
        let node_budget_exhausted = next_index == self.limits.max_nodes && body.has_more;
        let has_more = body.has_more && !node_budget_exhausted;
        let next_position = if has_more {
            Some(StreamedLogPosition {
                index: next_index,
                seed_filter: request.seed_filter.clone(),
                positive_refs: Vec::new(),
                lanes: body.lanes,
                text_graph: body.text_graph,
                medium_text_graph: body.medium_text_graph,
                next_graph_commit: body.next_graph_commit,
                walk: body.walk,
            })
        } else {
            None
        };
        let next_cursor = if has_more {
            Some(GraphCursor {
                snapshot_id: id.clone(),
                position: portable_position_token(&id, next_index, &session.key),
            })
        } else {
            None
        };
        let page = GraphPage {
            snapshot_id: id,
            refs: Vec::new(),
            nodes: body.nodes,
            layout: body.layout,
            opening_rails: body.opening_rails,
            open_lanes: Default::default(),
            marks: Default::default(),
            next_cursor,
            has_more,
            truncation: if node_budget_exhausted {
                Some(GraphTruncation::NodeBudgetExhausted)
            } else {
                body.truncated.then_some(GraphTruncation::ResponseSizeBudgetExhausted)
            },
        };
        if encoded_size(&page)? > self.limits.max_response_bytes {
            return Err(invalid("graph response exceeds its byte budget"));
        }
        if let Some(next_position) = next_position {
            let session = self
                .desktop_sessions
                .get_mut(&page.snapshot_id)
                .ok_or_else(|| invalid("graph session disappeared"))?;
            Self::store_desktop_position(&self.limits, session, next_index, next_position)?;
        }
        Ok(page)
    }
}
