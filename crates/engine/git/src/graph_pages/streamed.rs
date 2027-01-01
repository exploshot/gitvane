use super::*;

impl GraphPageStore {
    pub fn streamed_log_page_with_cursor_budget<F>(
        &self,
        repo_path: &str,
        request: &GraphPageRequest,
        selection: LogPageSelection<'_>,
        cursor_budget_bytes: usize,
        environment: GitEnvironmentPolicy,
        mut checkpoint: F,
    ) -> Result<GraphPage, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let LogPageSelection { positive_refs, filter, graph } = selection;
        if !self.portable {
            return Err(invalid("streamed log requires portable cursors"));
        }
        self.validate_limit(request.limit)?;
        if request.pinned_sha.is_some()
            || request.seed_filter.as_ref().is_some_and(|seed| seed.solo_ref.is_some())
        {
            return Err(invalid("invalid log page selection"));
        }
        validate_log_hidden_refs(request.seed_filter.as_ref())?;
        checkpoint()?;
        let has_hidden_refs =
            request.seed_filter.as_ref().is_some_and(|seed| !seed.hidden_refs.is_empty());
        let snapshot = if request.cursor.is_some() {
            capture_commit_graph_refs_for_log_resume(repo_path, positive_refs, has_hidden_refs)?
        } else {
            capture_commit_graph_refs_for_log(repo_path, positive_refs, has_hidden_refs)?
        };
        if snapshot.tips().len() > MAX_SEED_TIPS {
            return Err(invalid("repository exceeds the graph reference budget"));
        }
        let id = streamed_log_snapshot_id(
            &snapshot,
            request.seed_filter.as_ref(),
            positive_refs,
            filter,
            graph,
        )?;
        let repo = open_captured_repository(snapshot.repository_id(), PAGE_OPERATION)?;
        caller_config::apply(&repo, environment)?;
        let cursor_key = streamed_cursor_key(&repo)?;
        let position = if let Some(cursor) = &request.cursor {
            if cursor.snapshot_id != id {
                return Err(rejected(cursor, "repository history or log selection changed"));
            }
            decode_streamed_position(&repo, cursor, &id, &cursor_key)?
        } else {
            StreamedLogPosition {
                index: 0,
                seed_filter: request.seed_filter.clone(),
                positive_refs: positive_refs.to_vec(),
                lanes: Vec::new(),
                text_graph: TextGraphState::default(),
                medium_text_graph: TextGraphState::default(),
                next_graph_commit: None,
                walk: None,
            }
        };
        let hidden =
            request.seed_filter.as_ref().map_or(&[][..], |seed| seed.hidden_refs.as_slice());
        let tips =
            snapshot.tips().iter().map(|tip| tip.target_oid().to_owned()).collect::<Vec<_>>();
        let starts = if positive_refs.is_empty() { tips.as_slice() } else { positive_refs };
        let walk = LogWalk { repo: &repo, snapshot_id: &id, starts, hidden, filter, graph };
        let mut response_bytes = self.limits.max_response_bytes;
        let mut had_fitting_node = false;
        loop {
            let StreamedPageBody {
                nodes,
                layout,
                lanes,
                text_graph,
                medium_text_graph,
                next_graph_commit,
                opening_rails,
                truncated,
                has_more,
                walk: resume,
            } = self.streamed_page_body(
                &walk,
                &snapshot,
                &position,
                request.limit,
                StreamedPageFrame {
                    pinned_sha: None,
                    response_envelope_bytes: RESPONSE_ENVELOPE_BYTES,
                    response_bytes,
                },
                &mut checkpoint,
            )?;
            if had_fitting_node && nodes.is_empty() {
                return Err(invalid("log response cannot hold a commit and its cursor"));
            }
            had_fitting_node |= !nodes.is_empty();
            let next = position
                .index
                .checked_add(nodes.len())
                .ok_or_else(|| invalid("log cursor overflow"))?;
            let next_cursor = if has_more {
                Some(GraphCursor {
                    snapshot_id: id.clone(),
                    position: encode_streamed_position(
                        &repo,
                        &id,
                        &StreamedLogPosition {
                            index: next,
                            seed_filter: request.seed_filter.clone(),
                            positive_refs: positive_refs.to_vec(),
                            lanes,
                            text_graph,
                            medium_text_graph,
                            next_graph_commit,
                            walk: resume,
                        },
                        &cursor_key,
                        cursor_budget_bytes,
                    )?,
                })
            } else {
                None
            };
            let page = GraphPage {
                snapshot_id: id.clone(),
                refs: snapshot.graph_refs(),
                nodes,
                layout,
                opening_rails,
                open_lanes: Default::default(),
                marks: Default::default(),
                next_cursor,
                has_more,
                truncation: truncated.then_some(GraphTruncation::ResponseSizeBudgetExhausted),
            };
            let page_bytes = encoded_size(&page)?;
            if page_bytes <= self.limits.max_response_bytes {
                return Ok(page);
            }
            let cursor_bytes = page.next_cursor.as_ref().map_or(0, |cursor| cursor.position.len());
            let excess = page_bytes - self.limits.max_response_bytes;
            let reduction = if response_bytes == self.limits.max_response_bytes {
                cursor_bytes.max(excess)
            } else {
                excess
            };
            response_bytes = response_bytes
                .checked_sub(reduction)
                .filter(|budget| *budget > RESPONSE_ENVELOPE_BYTES)
                .ok_or_else(|| invalid("log response bound cannot hold a page"))?;
        }
    }

    pub(super) fn streamed_page_body<F>(
        &self,
        walk: &LogWalk<'_>,
        snapshot: &CommitGraphRefSnapshot,
        position: &StreamedLogPosition,
        limit: u32,
        frame: StreamedPageFrame<'_>,
        checkpoint: &mut F,
    ) -> Result<StreamedPageBody, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let StreamedPageFrame { pinned_sha, response_envelope_bytes, response_bytes } = frame;
        validate_log_filter(walk.filter)?;
        let count = usize::try_from(limit)
            .map_err(|_| invalid("log page limit is not representable"))?
            .checked_add(PAGE_LOOKAHEAD_NODES)
            .ok_or_else(|| invalid("log page limit overflow"))?;
        let plan = PagePlan::for_position(walk, position)?;
        let mut topo_walker = None;
        let mut dated_records = Vec::new();
        let oids = match &plan {
            _ if snapshot.tips().is_empty() && walk.starts.is_empty() => Vec::new(),
            PagePlan::Dated(dated) => {
                let seen = dated_seen(dated)?;
                let max_window =
                    count.checked_add(seen.len()).ok_or_else(|| invalid("log cursor overflow"))?;
                let mut window = count;
                loop {
                    let mut records = walk_log(
                        walk.repo,
                        &LogRange {
                            positive: &dated.queue,
                            hidden: walk.hidden,
                            filter: walk.filter,
                            order: LogOrder::Dated,
                            skip: 0,
                            count: Some(window),
                        },
                        checkpoint,
                    )?;
                    let exhausted = records.len() < window;
                    records.retain(|(oid, _, _)| !seen.contains_key(oid));
                    if records.len() >= count || exhausted || window == max_window {
                        records.truncate(count);
                        let oids = records.iter().map(|(oid, _, _)| *oid).collect();
                        dated_records = records;
                        break oids;
                    }
                    window = window
                        .checked_add(count)
                        .ok_or_else(|| invalid("log cursor overflow"))?
                        .min(max_window);
                }
            }
            PagePlan::Topo(resumed) => {
                let (positive, order) = match resumed {
                    Some(topo) => (topo.stack.as_slice(), LogOrder::Resumed),
                    None => (walk.starts, LogOrder::Topological),
                };
                let walker = topo_walker.insert(LogWalker::new(
                    walk.repo,
                    &LogRange {
                        positive,
                        hidden: &[],
                        filter: walk.filter,
                        order,
                        skip: 0,
                        count: Some(count),
                    },
                    checkpoint,
                )?);
                let mut oids = Vec::new();
                while let Some((oid, _, _)) = walker.next_record(checkpoint)? {
                    oids.push(oid);
                }
                oids
            }
            PagePlan::Replay => commit_ids(walk_log(
                walk.repo,
                &LogRange {
                    positive: walk.starts,
                    hidden: walk.hidden,
                    filter: walk.filter,
                    order: LogOrder::for_graph(walk.graph),
                    skip: position.index,
                    count: Some(count),
                },
                checkpoint,
            )?),
        };
        if position.index > 0 && oids.is_empty() {
            return Err(invalid("log cursor exceeds the revision walk"));
        }
        let mut opening_lanes = position.lanes.clone();
        if let Some(pinned_sha) = pinned_sha.filter(|_| position.index == 0) {
            let pinned_oid = crate::validation::parse_repository_oid(walk.repo, pinned_sha)
                .map_err(|_| invalid("pinned commit is not an object id"))?;
            let odb = walk.repo.odb().map_err(|error| git_err(PAGE_OPERATION, error))?;
            if odb.exists(pinned_oid) {
                let first = oids.first().copied();
                let tips = snapshot
                    .tips()
                    .iter()
                    .map(|tip| {
                        crate::validation::parse_repository_oid(walk.repo, tip.target_oid())
                            .map_err(|_| invalid("graph reference is not an object id"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if let Some(first) = first.filter(|first| *first != pinned_oid)
                    && pin_requires_reserved_lane(
                        walk.repo,
                        &tips,
                        first,
                        pinned_oid,
                        PinLaneWindow {
                            page_limit: limit as usize,
                            node_limit: self.limits.max_nodes,
                            page_oids: &oids,
                        },
                        |index| {
                            if index.is_multiple_of(CHECKPOINT_INTERVAL) {
                                checkpoint()?;
                            }
                            Ok(())
                        },
                    )?
                {
                    opening_lanes.push(Some(pinned_oid.to_string()));
                }
            }
        }
        checkpoint()?;
        let available = oids.len().min(limit as usize);
        let mut nodes = Vec::new();
        let odb = walk.repo.odb().map_err(|error| git_err(PAGE_OPERATION, error))?;
        let mut object_truncated = false;
        let mut wire_bytes = response_envelope_bytes;
        let mut resident_bytes = snapshot.repository_id().len();
        for tip in snapshot.tips() {
            resident_bytes += tip.name().len()
                + tip.target_oid().len()
                + std::mem::size_of::<crate::CommitGraphSeedTip>();
        }
        if resident_bytes > self.limits.max_session_bytes {
            return Err(invalid("graph references exceed the session byte budget"));
        }
        for (index, oid) in oids.iter().take(available).enumerate() {
            if index.is_multiple_of(CHECKPOINT_INTERVAL) {
                checkpoint()?;
            }
            let (object_bytes, _) =
                odb.read_header(*oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
            if object_bytes > response_bytes - wire_bytes
                || object_bytes > self.limits.max_session_bytes - resident_bytes
            {
                object_truncated = true;
                break;
            }
            let node = commit_node(walk.repo, *oid)?;
            let node_bytes = encoded_size(&node)?;
            let retained_bytes = node_bytes
                + std::mem::size_of::<CommitNode>()
                + node.parents.len() * std::mem::size_of::<String>()
                + std::mem::size_of::<usize>();
            if node_bytes + 2 > response_bytes - wire_bytes
                || retained_bytes > self.limits.max_session_bytes - resident_bytes
            {
                object_truncated = true;
                break;
            }
            wire_bytes += node_bytes + 2;
            resident_bytes += retained_bytes;
            nodes.push(node);
        }
        let mut end = nodes.len();
        let (layout, lanes, opening_rails) = loop {
            position
                .index
                .checked_add(end)
                .and_then(|row| row.checked_add(1))
                .ok_or_else(|| invalid("log cursor overflow"))?;
            let next_sha = oids.get(end).map(Oid::to_string);
            let (candidate, next_lanes) = engine_shared::layout_streamed(
                &nodes[..end],
                next_sha.as_deref(),
                position.index,
                &opening_lanes,
            );
            let rails = engine_shared::streamed_opening_rails(
                &opening_lanes,
                &nodes[..end],
                position.index,
                end,
            );
            let mut bytes = response_envelope_bytes + encoded_size(&rails)?;
            let mut fitting = 0;
            for (node, row) in nodes[..end].iter().zip(&candidate) {
                let next = encoded_size(node)? + encoded_size(row)? + 2;
                if bytes + next > response_bytes {
                    break;
                }
                bytes += next;
                fitting += 1;
            }
            if fitting == end {
                break (candidate, next_lanes, rails);
            }
            end = fitting;
        };
        let truncated = end < available || object_truncated;
        nodes.truncate(end);
        let has_more = end > 0 && end < oids.len();
        let mut text_graph = TextGraph::resume(&position.text_graph);
        let mut medium_text_graph = TextGraph::resume(&position.medium_text_graph);
        let next_graph_commit = if walk.graph {
            let mut parent_rows = nodes.iter().map(|node| node.parents.clone()).collect::<Vec<_>>();
            let next_oid = if has_more {
                let next_oid =
                    oids.get(end).ok_or_else(|| invalid("log page has no next commit"))?;
                let next_commit = walk
                    .repo
                    .find_commit(*next_oid)
                    .map_err(|error| git_err(PAGE_OPERATION, error))?;
                parent_rows.push(next_commit.parent_ids().map(|oid| oid.to_string()).collect());
                Some(next_oid)
            } else {
                None
            };
            let mut visible_parents = visible_graph_parents_batch(
                walk.repo,
                &parent_rows,
                walk.hidden,
                walk.filter,
                self.limits.max_parent_walk_time,
            )?;
            let next_graph_commit = match next_oid {
                Some(next_oid) => Some(TextGraphCommit {
                    sha: next_oid.to_string(),
                    parents: visible_parents
                        .pop()
                        .ok_or_else(|| invalid("log page has no following parents"))?,
                }),
                None => None,
            };
            for (node, parents) in nodes.iter().zip(&visible_parents) {
                let parents = parents
                    .iter()
                    .filter(|parent| node.parents.contains(parent))
                    .cloned()
                    .collect::<Vec<_>>();
                text_graph.advance(&node.sha, &parents)?;
                medium_text_graph.update(&node.sha, &parents)?;
                if position.index > 0 || node.sha != nodes[0].sha {
                    medium_text_graph.separator_line()?;
                }
                while !medium_text_graph.is_finished() {
                    medium_text_graph.next_line()?;
                }
            }
            next_graph_commit
        } else {
            None
        };
        let text_graph = text_graph.state()?;
        let medium_text_graph = medium_text_graph.state()?;
        let resumed = position.index > 0;
        let boundary = end.checked_sub(1).and_then(|row| oids.get(row).copied());
        let next_walk = match (boundary, &plan) {
            (Some(last), PagePlan::Dated(dated)) if has_more || resumed => {
                if walk.filter == &LogFilter::default() {
                    advance_dated_records(
                        walk,
                        dated,
                        &dated_records[..end],
                        last,
                        has_more,
                        checkpoint,
                    )?
                } else {
                    advance_dated(walk, dated, last, has_more, checkpoint)?
                }
            }
            (Some(last), PagePlan::Topo(_)) if has_more => {
                let walker = topo_walker
                    .as_ref()
                    .ok_or_else(|| unresumable(walk.snapshot_id, WALK_INCOMPLETE))?;
                Some(match walker.frontier(last)? {
                    Some(stack) if stack.len() <= MAX_FRONTIER_COMMITS => {
                        ResumeWalk::Topo(TopoWalk { stack })
                    }
                    _ => ResumeWalk::Replay,
                })
            }
            (Some(_), PagePlan::Replay) if has_more => Some(ResumeWalk::Replay),
            _ => None,
        };
        Ok(StreamedPageBody {
            nodes,
            layout,
            lanes,
            text_graph,
            medium_text_graph,
            next_graph_commit,
            opening_rails,
            truncated,
            has_more,
            walk: next_walk,
        })
    }
}
