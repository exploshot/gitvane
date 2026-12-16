class FakeChild:
    def __init__(self, output, code=0):
        self.stdout = iter(output.splitlines(keepends=True))
        self.returncode = code

    def wait(self):
        return self.returncode
