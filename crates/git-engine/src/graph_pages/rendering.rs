use super::*;

const MAX_RENDERED_LOG_BYTES: usize = (shared_types::remote_protocol::MAX_RESPONSE_BYTES
    - MAX_RESPONSE_BYTES
    - REMOTE_RESPONSE_ENVELOPE_BYTES)
    / MAX_JSON_BYTES_PER_TEXT_BYTE;

pub(super) fn pin_requires_reserved_lane<F>(
    repo: &Repository,
    tips: &[Oid],
    first: Oid,
    pin: Oid,
    window: PinLaneWindow<'_>,
    mut visit: F,
) -> Result<bool, Error>
where
    F: FnMut(usize) -> Result<(), Error>,
{
    let PinLaneWindow { page_limit, node_limit, page_oids } = window;
    let page_boundary = page_limit
        .checked_add(PAGE_LOOKAHEAD_NODES)
        .ok_or_else(|| invalid("graph page limit overflow"))?;
    let walk_limit = page_boundary.min(node_limit);
    let page_oids = &page_oids[..page_oids.len().min(walk_limit)];
    let mut page_order = HashMap::new();
    for (index, oid) in page_oids.iter().enumerate() {
        page_order.entry(*oid).or_insert(index);
    }
    let boundary = page_oids.get(page_limit).copied();
    let mut queue = BinaryHeap::new();
    let mut known = HashSet::new();
    let mut loaded = 0;
    for oid in tips.iter().copied().chain([first, pin]) {
        if let Some(order) = page_order.get(&oid).copied().filter(|_| known.insert(oid)) {
            let commit = repo.find_commit(oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
            let parents = pin_commit_parents(&commit)?;
            visit(loaded)?;
            loaded += 1;
            queue.push((std::cmp::Reverse(order), oid, parents));
        }
    }
    let mut first_parent = Some(first);
    let mut chain_reaches_pin = false;
    let mut pin_seen = false;
    let mut yielded = 0;
    while yielded < walk_limit {
        let Some((_, oid, parents)) = queue.pop() else { break };
        if boundary == Some(oid) {
            continue;
        }
        yielded += 1;
        if oid == pin {
            pin_seen = true;
            if chain_reaches_pin {
                return Ok(false);
            }
        }
        if first_parent == Some(oid) {
            chain_reaches_pin |= parents.contains(&pin);
            first_parent = parents.first().copied();
        }
        if yielded == walk_limit {
            break;
        }
        for parent in parents {
            if let Some(order) = page_order.get(&parent).copied().filter(|_| known.insert(parent)) {
                let parent_commit =
                    repo.find_commit(parent).map_err(|error| git_err(PAGE_OPERATION, error))?;
                let parent_parents = pin_commit_parents(&parent_commit)?;
                visit(loaded)?;
                loaded += 1;
                queue.push((std::cmp::Reverse(order), parent, parent_parents));
            }
        }
    }
    if pin_seen || boundary == Some(pin) {
        return Ok(!chain_reaches_pin);
    }
    Ok(false)
}

fn pin_commit_parents(commit: &Commit<'_>) -> Result<Vec<Oid>, Error> {
    (0..commit.parent_count())
        .map(|index| commit.parent_id(index).map_err(|error| git_err(PAGE_OPERATION, error)))
        .collect()
}

pub fn render_stock_log<F>(
    repo_path: &str,
    options: StockLogOptions<'_>,
    positive_refs: &[String],
    hidden_refs: &[String],
    filter: &LogFilter,
    environment: GitEnvironmentPolicy,
    mut checkpoint: F,
) -> Result<String, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    let StockLogOptions { graph, oneline, skip: start, commits } = options;
    if commits.is_empty() {
        return Ok(String::new());
    }
    if !(graph || oneline)
        || commits.len() > MAX_PAGE_NODES as usize
        || positive_refs
            .iter()
            .chain(hidden_refs)
            .chain(commits)
            .any(|reference| !crate::validation::is_canonical_oid(reference))
    {
        return Err(invalid("invalid log rendering selection"));
    }
    let count = start
        .checked_add(commits.len())
        .and_then(|end| end.checked_add(PAGE_LOOKAHEAD_NODES))
        .ok_or_else(|| invalid("log rendering overflow"))?;
    let repo = caller_config::open(repo_path, environment)?;
    let log_text = LogText::new(&repo, oneline)?;
    let mut text = String::new();
    if !graph {
        for commit in commits {
            let body = log_text.render(crate::validation::validated_oid(commit)?, None)?;
            push_graph_line(&mut text, "", body.trim_end_matches('\n'))?;
        }
        return Ok(text);
    }
    let rows = drawn_commits(
        &repo,
        &LogRange {
            positive: positive_refs,
            hidden: hidden_refs,
            filter,
            order: LogOrder::Topological,
            skip: 0,
            count: Some(count),
        },
        &mut checkpoint,
    )?;
    if rows.len() + PAGE_LOOKAHEAD_NODES < count {
        return Err(invalid("log rendering omits a selected commit"));
    }
    let mut drawing = TextGraph::default();
    for (index, row) in rows.iter().enumerate() {
        let sha = row.oid.to_string();
        drawing.update(&sha, &row.drawn_parents)?;
        let mut lead = String::new();
        if !oneline && index > 0 {
            push_graph_line(&mut lead, &drawing.separator_line()?, "")?;
        }
        let commit_prefix = push_lead_lines(&mut lead, &mut drawing)?;
        if start == 0 || index > start {
            for line in lead.lines() {
                push_graph_line(&mut text, line, "")?;
            }
        }
        let Some(position) = index.checked_sub(start) else {
            while !drawing.is_finished() {
                drawing.next_line()?;
            }
            continue;
        };
        let Some(commit) = commits.get(position) else { break };
        if *commit != sha {
            return Err(invalid("log rendering diverges from the page commits"));
        }
        let body = log_text.render(row.oid, Some(&row.parents))?;
        push_graph_body(&mut text, &mut drawing, &commit_prefix, &body)?;
    }
    Ok(text)
}

pub fn capture_graph_render_state(
    repo_path: &str,
    cursor: Option<&GraphCursor>,
) -> Result<Option<GraphRenderState>, Error> {
    let Some(cursor) = cursor else { return Ok(None) };
    let repo = open_repository(repo_path)?;
    let key = streamed_cursor_key(&repo)?;
    let position = decode_streamed_position(&repo, cursor, &cursor.snapshot_id, &key)?;
    Ok(Some(GraphRenderState { snapshot_id: cursor.snapshot_id.clone(), position }))
}

pub fn capture_streamed_log_selection(
    repo_path: &str,
    cursor: &GraphCursor,
) -> Result<(Option<GraphSeedFilter>, Vec<String>), Error> {
    let repo = open_repository(repo_path)?;
    let key = streamed_cursor_key(&repo)?;
    let state = decode_streamed_position(&repo, cursor, &cursor.snapshot_id, &key)?;
    Ok((state.seed_filter, state.positive_refs))
}

pub fn render_graph_page_with_input_state(
    repo_path: &str,
    input: Option<&GraphRenderState>,
    page: &GraphPage,
    oneline: bool,
    hidden_refs: &[String],
    filter: &LogFilter,
    walk: GraphParentWalkOptions,
) -> Result<String, Error> {
    let repo = caller_config::open(repo_path, walk.environment)?;
    if input.is_some_and(|input| input.snapshot_id != page.snapshot_id) {
        return Err(invalid("graph page snapshot changed"));
    }
    let mut graph = input.map_or_else(TextGraph::default, |input| {
        TextGraph::resume(if oneline {
            &input.position.text_graph
        } else {
            &input.position.medium_text_graph
        })
    });
    let mut text = String::new();
    let next_graph_commit = if let Some(cursor) = &page.next_cursor {
        let key = streamed_cursor_key(&repo)?;
        decode_streamed_position(&repo, cursor, &page.snapshot_id, &key)?.next_graph_commit
    } else {
        None
    };
    let parent_rows = page.nodes.iter().map(|node| node.parents.clone()).collect::<Vec<_>>();
    let visible_parents =
        visible_graph_parents_batch(&repo, &parent_rows, hidden_refs, filter, walk.time_budget)?;
    let log_text = LogText::new(&repo, oneline)?;
    for (index, (node, parents)) in page.nodes.iter().zip(&visible_parents).enumerate() {
        let parents = parents
            .iter()
            .filter(|parent| node.parents.contains(parent))
            .cloned()
            .collect::<Vec<_>>();
        graph.update(&node.sha, &parents)?;
        if !oneline && (index > 0 || input.is_some()) {
            let separator = graph.separator_line()?;
            if index > 0 {
                push_graph_line(&mut text, &separator, "")?;
            }
        }
        let commit_prefix = push_lead_lines(&mut text, &mut graph)?;
        let body = log_text.render(crate::validation::validated_oid(&node.sha)?, None)?;
        push_graph_body(&mut text, &mut graph, &commit_prefix, &body)?;
    }
    if !oneline && page.has_more && !page.nodes.is_empty() {
        let mut next =
            next_graph_commit.ok_or_else(|| invalid("graph page has no following commit"))?;
        let next_oid = crate::validation::validated_oid(&next.sha)?;
        let next_commit =
            repo.find_commit(next_oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
        let raw_parents = next_commit.parent_ids().map(|oid| oid.to_string()).collect::<Vec<_>>();
        next.parents.retain(|parent| raw_parents.contains(parent));
        let mut lookahead = graph.clone();
        lookahead.update(&next.sha, &next.parents)?;
        push_graph_line(&mut text, &lookahead.separator_line()?, "")?;
    }
    Ok(text)
}

fn push_lead_lines(text: &mut String, graph: &mut TextGraph) -> Result<String, Error> {
    loop {
        let line = graph.next_line()?;
        if line.is_commit {
            return Ok(line.prefix);
        }
        push_graph_line(text, &line.prefix, "")?;
    }
}

fn push_graph_body(
    text: &mut String,
    graph: &mut TextGraph,
    commit_prefix: &str,
    body: &str,
) -> Result<(), Error> {
    let mut lines = body.lines();
    let first = lines.next().ok_or_else(|| invalid("log rendering has no commit line"))?;
    push_graph_line(text, commit_prefix, first)?;
    for line in lines {
        push_graph_line(text, &graph.next_line()?.prefix, line)?;
    }
    while !graph.is_finished() {
        push_graph_line(text, &graph.next_line()?.prefix, "")?;
    }
    Ok(())
}

pub(super) fn visible_graph_parents_batch(
    repo: &Repository,
    parent_rows: &[Vec<String>],
    hidden_refs: &[String],
    filter: &LogFilter,
    time_budget: Option<Duration>,
) -> Result<Vec<Vec<String>>, Error> {
    let deadline = graph_walk_deadline(time_budget)?;
    if hidden_refs.is_empty() && filter == &LogFilter::default() {
        check_graph_parent_deadline(deadline)?;
        return Ok(parent_rows
            .iter()
            .map(|row| {
                let mut visible = Vec::new();
                for parent in row {
                    if !visible.contains(parent) {
                        visible.push(parent.clone());
                    }
                }
                visible
            })
            .collect());
    }
    let parents = parent_rows.iter().flatten().cloned().collect::<BTreeSet<_>>();
    let parents = parents.into_iter().collect::<Vec<_>>();
    if parents.is_empty() {
        check_graph_parent_deadline(deadline)?;
        return Ok(parent_rows.iter().map(|_| Vec::new()).collect());
    }
    let visible_parents = walk_log(
        repo,
        &LogRange {
            positive: &parents,
            hidden: &[],
            filter,
            order: LogOrder::Unwalked,
            skip: 0,
            count: None,
        },
        &mut || check_graph_parent_deadline(deadline),
    )?;
    let mut visible_parents = visible_parents
        .into_iter()
        .map(|(oid, _, _)| (oid, oid.to_string()))
        .collect::<HashMap<_, _>>();
    let hidden_tips = hidden_refs
        .iter()
        .map(|reference| {
            if reference.starts_with("refs/") {
                repo.find_reference(reference)
                    .and_then(|resolved| resolved.peel_to_commit())
                    .map(|commit| commit.id())
                    .map_err(|error| git_err(PAGE_OPERATION, error))
            } else {
                let oid = crate::validation::validated_oid(reference)?;
                repo.find_commit(oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
                Ok(oid)
            }
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let hidden_tip_set = hidden_tips.iter().copied().collect::<HashSet<_>>();
    visible_parents.retain(|oid, _| !hidden_tip_set.contains(oid));
    if !visible_parents.is_empty() && !hidden_tips.is_empty() {
        let mut pending = hidden_tips.into_iter().rev().collect::<Vec<_>>();
        let mut visited = HashSet::new();
        let mut missing_ancestor = None;
        while let Some(oid) = pending.pop() {
            check_graph_parent_deadline(deadline)?;
            if !visited.insert(oid) {
                continue;
            }
            visible_parents.remove(&oid);
            if visible_parents.is_empty() {
                break;
            }
            match repo.find_commit(oid) {
                Ok(commit) => pending.extend(commit.parent_ids().rev()),
                Err(error) if error.code() == ErrorCode::NotFound => {
                    if missing_ancestor.is_none() {
                        missing_ancestor = Some(git_err(PAGE_OPERATION, error));
                    }
                }
                Err(error) => {
                    check_graph_parent_deadline(deadline)?;
                    return Err(git_err(PAGE_OPERATION, error));
                }
            }
        }
        check_graph_parent_deadline(deadline)?;
        if let Some(error) = missing_ancestor.filter(|_| !visible_parents.is_empty()) {
            return Err(error);
        }
    }
    check_graph_parent_deadline(deadline)?;
    let visible_parent_set = visible_parents.into_values().collect::<HashSet<_>>();
    Ok(parent_rows
        .iter()
        .map(|row| {
            let mut visible = Vec::new();
            for parent in row {
                if visible_parent_set.contains(parent) && !visible.contains(parent) {
                    visible.push(parent.clone());
                }
            }
            visible
        })
        .collect())
}

fn graph_walk_deadline(time_budget: Option<Duration>) -> Result<Option<Instant>, Error> {
    time_budget
        .map(|budget| {
            Instant::now()
                .checked_add(budget)
                .ok_or_else(|| invalid("graph parent time budget exceeds clock range"))
        })
        .transpose()
}

fn check_graph_parent_deadline(deadline: Option<Instant>) -> Result<(), Error> {
    if deadline.is_some_and(|limit| Instant::now() >= limit) {
        return Err(invalid("filtered graph parent exceeds the page time budget"));
    }
    Ok(())
}

fn push_graph_line(text: &mut String, prefix: &str, line: &str) -> Result<(), Error> {
    if text.len() + prefix.len() + line.len() + 1 > MAX_RENDERED_LOG_BYTES {
        return Err(invalid("rendered log exceeds the remote response budget"));
    }
    text.push_str(prefix);
    text.push_str(line);
    text.push('\n');
    Ok(())
}
