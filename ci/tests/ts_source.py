VERIFY_SIGNATURE = (
    "async verify(@argument({ ignore: SOURCE_IGNORE }) source: Directory, "
    "tests: boolean = true, runId: string = ''): Promise<string> {"
)


def function_body(text, signature):
    start = text.index(signature)
    open_index = start + len(signature)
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
