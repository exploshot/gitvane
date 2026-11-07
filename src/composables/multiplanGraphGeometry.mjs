const NODE_WIDTH = 186;
const NODE_HEIGHT = 80;
const ROW_GAP = 22;
const BAND_TOP = 42;
const BAND_BOTTOM = 18;
const MIN_CHANNEL = 104;
const MIN_BAND_GAP = 48;
const TRACK_SPACING = 10;
const CHANNEL_INSET = 16;
const RECT_CLEARANCE = 4;
const WEST_PORT_OFFSET = 0.5;
const GAP_CENTRE_OFFSET = 0.5;
const BAND_INSET = 24;
const BOTH_SIDES = 2;

const edgeId = (edge, index) => edge.id ?? `edge-${index}`;
const keyOf = node => node.key ?? node.id;
const laneOf = node => node.group ?? node.lane;

function reachable(start, goal, outgoing) {
  const seen = new Set();
  const pending = [start];
  while (pending.length) {
    const key = pending.pop();
    if (key === goal) return true;
    if (seen.has(key)) continue;
    seen.add(key);
    pending.push(...outgoing.get(key));
  }
  return false;
}

function topological(keys, outgoing) {
  const incoming = new Map(keys.map(key => [key, 0]));
  for (const targets of outgoing.values()) for (const target of targets) incoming.set(target, incoming.get(target) + 1);
  const ready = keys.filter(key => incoming.get(key) === 0).sort();
  const order = [];
  while (ready.length) {
    const key = ready.shift();
    order.push(key);
    for (const target of outgoing.get(key)) {
      incoming.set(target, incoming.get(target) - 1);
      if (incoming.get(target) === 0) {
        ready.push(target);
        ready.sort();
      }
    }
  }
  return order;
}

function greedyTracks(intervals) {
  const ends = [];
  const assigned = new Map();
  for (const interval of intervals.sort((a, b) => a.low - b.low || a.high - b.high || a.id.localeCompare(b.id))) {
    let track = ends.findIndex(end => end < interval.low);
    if (track < 0) track = ends.length;
    ends[track] = interval.high;
    assigned.set(interval.id, track);
  }
  return {assigned, count: ends.length};
}

export function layoutGraph(model) {
  const inputNodes = model.nodes;
  const inputEdges = model.edges.map((edge, index) => ({...edge, id: edgeId(edge, index)}));
  const keys = inputNodes.map(keyOf);
  const byKey = new Map(inputNodes.map(node => [keyOf(node), node]));
  const lanes = [...new Set(inputNodes.map(laneOf))];
  const blocking = inputEdges.filter(edge => edge.kind !== 'relates');
  const outgoing = new Map(keys.map(key => [key, []]));
  for (const edge of blocking) outgoing.get(edge.from).push(edge.to);
  const blockingOrder = topological(keys, outgoing);
  if (blockingOrder.length !== keys.length) {
    const edgeIds = blocking.filter(edge => reachable(edge.to, edge.from, outgoing)).map(edge => edge.id);
    return {type: 'cycle', edgeIds};
  }
  for (const edge of inputEdges.filter(edge => edge.kind === 'relates').sort((a, b) => a.id.localeCompare(b.id))) {
    if (edge.from !== edge.to && !reachable(edge.to, edge.from, outgoing)) outgoing.get(edge.from).push(edge.to);
  }
  const order = topological(keys, outgoing);
  const depth = new Map(keys.map(key => [key, 0]));
  for (const key of order) for (const target of outgoing.get(key)) depth.set(target, Math.max(depth.get(target), depth.get(key) + 1));
  const columnCount = Math.max(0, ...depth.values()) + 1;
  const predecessors = new Map(keys.map(key => [key, []]));
  for (const [source, targets] of outgoing) for (const target of targets) predecessors.get(target).push(source);
  const rows = new Map();
  const cells = new Map();
  for (let col = 0; col < columnCount; col++) for (const lane of lanes) {
    const members = keys.filter(key => depth.get(key) === col && laneOf(byKey.get(key)) === lane);
    const barycenter = key => {
      const prior = predecessors.get(key).filter(source => rows.has(source));
      return prior.length ? prior.reduce((sum, source) => sum + rows.get(source), 0) / prior.length : Number.POSITIVE_INFINITY;
    };
    members.sort((a, b) => barycenter(a) - barycenter(b) || a.localeCompare(b));
    members.forEach((key, row) => rows.set(key, row));
    cells.set(`${lane}:${col}`, members);
  }
  const bandRows = lanes.map(lane => Math.max(1, ...Array.from({length: columnCount}, (_, col) => cells.get(`${lane}:${col}`).length)));
  const bandHeights = bandRows.map(count => BAND_TOP + count * NODE_HEIGHT + (count - 1) * ROW_GAP + BAND_BOTTOM);
  const laneIndex = new Map(lanes.map((lane, index) => [lane, index]));
  const routePlan = inputEdges.map(edge => {
    const sourceCol = depth.get(edge.from);
    const targetCol = depth.get(edge.to);
    const sourceBand = laneIndex.get(laneOf(byKey.get(edge.from)));
    const targetBand = laneIndex.get(laneOf(byKey.get(edge.to)));
    const adjacent = targetCol === sourceCol + 1;
    const gap = adjacent ? null : targetBand > sourceBand ? sourceBand + 1 : targetBand < sourceBand ? sourceBand : sourceBand < lanes.length - 1 ? sourceBand + 1 : sourceBand;
    return {...edge, sourceCol, targetCol, sourceBand, targetBand, adjacent, gap, sourceChannel: sourceCol + 1, targetChannel: targetCol};
  });
  const channelEdges = Array.from({length: columnCount + 1}, () => []);
  const gapEdges = Array.from({length: lanes.length + 1}, () => []);
  for (const route of routePlan) {
    const sourceEnd = route.adjacent ? route.targetBand : route.gap - GAP_CENTRE_OFFSET;
    channelEdges[route.sourceChannel].push({id: route.id, low: Math.min(route.sourceBand, sourceEnd), high: Math.max(route.sourceBand, sourceEnd)});
    if (!route.adjacent && route.targetChannel !== route.sourceChannel) {
      const gapPosition = route.gap - GAP_CENTRE_OFFSET;
      channelEdges[route.targetChannel].push({id: route.id, low: Math.min(gapPosition, route.targetBand), high: Math.max(gapPosition, route.targetBand)});
    }
    if (route.gap !== null) gapEdges[route.gap].push({id: route.id, low: Math.min(route.sourceChannel, route.targetChannel), high: Math.max(route.sourceChannel, route.targetChannel)});
  }
  const channelTracks = channelEdges.map(greedyTracks);
  const gapTracks = gapEdges.map(greedyTracks);
  const channelWidths = channelTracks.map(tracks => Math.max(MIN_CHANNEL, BOTH_SIDES * CHANNEL_INSET + TRACK_SPACING * tracks.count));
  const gapHeights = gapTracks.map(tracks => Math.max(MIN_BAND_GAP, BOTH_SIDES * CHANNEL_INSET + TRACK_SPACING * tracks.count));
  const columnX = [];
  let x = channelWidths[0];
  for (let col = 0; col < columnCount; col++) {
    columnX.push(x);
    x += NODE_WIDTH + channelWidths[col + 1];
  }
  const width = x;
  const bands = [];
  let y = gapHeights[0];
  for (let index = 0; index < lanes.length; index++) {
    bands.push({lane: lanes[index], x: BAND_INSET, y, width: width - BOTH_SIDES * BAND_INSET, height: bandHeights[index]});
    y += bandHeights[index] + gapHeights[index + 1];
  }
  const height = y;
  const nodes = {};
  for (const key of keys) {
    const col = depth.get(key);
    const band = laneIndex.get(laneOf(byKey.get(key)));
    nodes[key] = {x: columnX[col], y: bands[band].y + BAND_TOP + rows.get(key) * (NODE_HEIGHT + ROW_GAP), w: NODE_WIDTH, h: NODE_HEIGHT, col, band};
  }
  const sideEdges = new Map(keys.map(key => [key, {east: [], west: []}]));
  for (const route of routePlan) {
    sideEdges.get(route.from).east.push(route.id);
    sideEdges.get(route.to).west.push(route.id);
  }
  for (const sides of sideEdges.values()) {
    sides.east.sort();
    sides.west.sort();
  }
  const trackX = (channel, id) => {
    const left = channel === 0 ? 0 : columnX[channel - 1] + NODE_WIDTH;
    return left + CHANNEL_INSET + TRACK_SPACING * channelTracks[channel].assigned.get(id);
  };
  const trackY = (gap, id) => {
    const top = gap === 0 ? 0 : bands[gap - 1].y + bands[gap - 1].height;
    return top + CHANNEL_INSET + TRACK_SPACING * gapTracks[gap].assigned.get(id);
  };
  const routedEdges = routePlan.map(route => {
    const source = nodes[route.from], target = nodes[route.to];
    const east = sideEdges.get(route.from).east;
    const west = sideEdges.get(route.to).west;
    const sy = source.y + source.h * (east.indexOf(route.id) + 1) / (east.length + 1);
    const ty = target.y + target.h * (west.indexOf(route.id) + 1) / (west.length + 1) + WEST_PORT_OFFSET;
    const sx = source.x + source.w, tx = target.x;
    const startX = trackX(route.sourceChannel, route.id);
    const points = route.adjacent ? [[sx, sy], [startX, sy], [startX, ty], [tx, ty]] : [[sx, sy], [startX, sy], [startX, trackY(route.gap, route.id)], [trackX(route.targetChannel, route.id), trackY(route.gap, route.id)], [trackX(route.targetChannel, route.id), ty], [tx, ty]];
    return {id: route.id, from: route.from, to: route.to, kind: route.kind, points, critical: Boolean(route.critical)};
  });
  return {columns: columnX.map((at, col) => ({col, x: at})), bands, nodes, edges: routedEdges, width, height};
}

function intersects(segment, rect) {
  const [[ax, ay], [bx, by]] = segment;
  const left = rect.x - RECT_CLEARANCE, right = rect.x + rect.w + RECT_CLEARANCE;
  const top = rect.y - RECT_CLEARANCE, bottom = rect.y + rect.h + RECT_CLEARANCE;
  if (ax === bx) return ax >= left && ax <= right && Math.max(Math.min(ay, by), top) <= Math.min(Math.max(ay, by), bottom);
  return ay >= top && ay <= bottom && Math.max(Math.min(ax, bx), left) <= Math.min(Math.max(ax, bx), right);
}

function overlaps(a, b) {
  const [[ax, ay], [bx, by]] = a, [[cx, cy], [dx, dy]] = b;
  if (ax === bx && cx === dx && ax === cx) return Math.max(Math.min(ay, by), Math.min(cy, dy)) < Math.min(Math.max(ay, by), Math.max(cy, dy));
  if (ay === by && cy === dy && ay === cy) return Math.max(Math.min(ax, bx), Math.min(cx, dx)) < Math.min(Math.max(ax, bx), Math.max(cx, dx));
  return false;
}

export function checkGraphLayout(model, layout) {
  if (layout.type === 'cycle') return {type: 'cycle', edgeIds: layout.edgeIds};
  const segments = layout.edges.flatMap(edge => edge.points.slice(1).map((point, index) => ({edge, index, segment: [edge.points[index], point]})));
  const endpoints = layout.edges.flatMap(edge => [edge.points[0], edge.points.at(-1)].map(point => point.join(',')));
  const blocking = layout.edges.filter(edge => edge.kind !== 'relates');
  const violations = {
    blockingForward: blocking.filter(edge => layout.nodes[edge.to].col <= layout.nodes[edge.from].col).map(edge => edge.id),
    nodeIntersections: segments.flatMap(({edge, index, segment}) => Object.entries(layout.nodes).filter(([key, rect]) => !(key === edge.from && index === 0) && !(key === edge.to && index === edge.points.length - 2) && intersects(segment, rect)).map(([key]) => `${edge.id}:${key}`)),
    collinearOverlaps: segments.flatMap((a, index) => segments.slice(index + 1).filter(b => a.edge.id !== b.edge.id && overlaps(a.segment, b.segment)).map(b => `${a.edge.id}:${b.edge.id}`)),
    sharedEndpoints: endpoints.length - new Set(endpoints).size,
    nodesOutsideBands: model.nodes.map(node => keyOf(node)).filter(key => {const rect = layout.nodes[key], band = layout.bands[rect.band];return rect.x < band.x || rect.x + rect.w > band.x + band.width || rect.y < band.y || rect.y + rect.h > band.y + band.height})
  };
  return {
    blockingForward: violations.blockingForward.length === 0,
    noNodeIntersections: violations.nodeIntersections.length === 0,
    noCollinearOverlaps: violations.collinearOverlaps.length === 0,
    uniqueEndpoints: violations.sharedEndpoints === 0,
    nodesInBand: violations.nodesOutsideBands.length === 0,
    populations: {nodes: model.nodes.length, edges: layout.edges.length, blocking: blocking.length, segments: segments.length, endpoints: endpoints.length, bands: layout.bands.length},
    violations
  };
}
