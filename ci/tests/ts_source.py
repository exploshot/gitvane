import re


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
