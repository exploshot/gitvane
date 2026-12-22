import ast
import re

VERIFY_SIGNATURE = (
    "private async verifyBody(source: Directory, "
    "tests: boolean = true, runId: string = '', cargoJobs: number = 0, laneConcurrency: number = 0, reportAll: boolean = false, macosSdk?: Directory, laneGates: LaneGate[] = [], timeoutMs: number = VERIFY_TIMEOUT_MS, changedPaths?: File, lanes: string = '', buildCommit: string = ''): Promise<string> {"
)

LANE_NAMES_PATH = 'ci/src/verify-lane-names.ts'
LANE_RUNNERS_SIGNATURE = (
    "const laneRunners: Record<(typeof VERIFY_LANE_NAMES)[number], "
    "() => Promise<string>> = {"
)
LANE_RUNNER_ENTRY = re.compile(r'(\w+): \(\) => (.+?),\n')
DISCOVERY_PROBE_SIGNATURE = 'const discoveryProbe = (root: string, subject: string) =>'


def brace_body(text, open_index):
    assert text[open_index - 1] == '{'
    depth = 1
    index = open_index
    while depth > 0:
        character = text[index]
        if character == '{':
            depth += 1
        elif character == '}':
            depth -= 1
        index += 1
    return text[open_index:index - 1]


def function_body(text, signature):
    start = text.index(signature)
    open_index = start + len(signature)
    body = brace_body(text, open_index)
    delegated = re.fullmatch(r'\s*(?:await this\.fetchCargoRegistry\(source\)\s*)?return this\.(\w+Body)\([^;]+\)\s*', body)
    if delegated:
        match = re.search(rf'  private async {delegated.group(1)}\(', text)
        assert match is not None
        return brace_body(text, text.index('{', match.end()) + 1)
    return body


def method_body(text, name, follow=True):
    match = re.search(rf'^  (?:(?:private|public) )?(?:async )?{re.escape(name)}\([\s\S]*?\): Promise<[^>]+> \{{', text, re.MULTILINE)
    assert match is not None, name
    return function_body(text, match.group()) if follow else brace_body(text, match.end())


def lane_names(root):
    text = (root / LANE_NAMES_PATH).read_text()
    match = re.search(r'export const VERIFY_LANE_NAMES = (\[.*?\]) as const', text, re.DOTALL)
    assert match is not None
    names = ast.literal_eval(match.group(1))
    assert isinstance(names, list)
    assert len(names) > 0
    return names


def lane_runners(verify_body):
    start = verify_body.index(LANE_RUNNERS_SIGNATURE) + len(LANE_RUNNERS_SIGNATURE)
    object_body = brace_body(verify_body, start)
    runners = dict(LANE_RUNNER_ENTRY.findall(object_body))
    assert len(runners) > 0
    return runners


def discovery_probe_body(text):
    start = text.index(DISCOVERY_PROBE_SIGNATURE) + len(DISCOVERY_PROBE_SIGNATURE)
    end = text.index('\nconst ', start)
    return text[start:end]
