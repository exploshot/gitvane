PROCESS_START_SECONDS = 120
LOAD_MARGIN_SECONDS = 10


def ceiling(bound_seconds):
    return bound_seconds + LOAD_MARGIN_SECONDS


def outlasting(bound_seconds):
    return ceiling(bound_seconds) + LOAD_MARGIN_SECONDS
