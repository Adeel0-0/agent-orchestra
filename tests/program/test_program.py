"""Tests of the whole program from outside, on Linux: what ends it, and typing the key.

They run the real program with a made-up agent, on a terminal of their own where that matters.
No real agent, account, key or network can be reached: a shell script is the only agent on
PATH, the keyring points nowhere or at a socket of the test, and the proxy refuses everything.

    cargo build -p orchestra
    ORCHESTRA_PROGRAM=target/debug/orchestra python3 -m unittest -v tests/program/test_program.py

Only Python's standard library is needed. Ported from the comparison with the Go program, which
gave the same results on 2026-12-28, before the Go code was removed.
"""

import errno
import fcntl
import json
import os
import pty
import select
import signal
import socket
import struct
import subprocess
import tempfile
import termios
import threading
import time
import unittest
import urllib.request
from pathlib import Path

PROGRAM = str(Path(os.environ["ORCHESTRA_PROGRAM"]).resolve())
LIMIT = 30  # seconds for one step
PROMPT = "OpenRouter API key (hidden): "
SECRET = "sk-or-v1-made-up"

# A `claude` that says "working", again whenever the file `more` exists, and never ends. As
# `verify` it is the project's Verify command.
AGENT = """#!/bin/sh
case "$1 $2" in
"--version "*) echo "fake 1.0"; exit 0 ;;
"auth status") exit 0 ;;
esac
echo '{"type":"system","subtype":"init","session_id":"s-1","model":"m"}'
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"working"}]}}'
echo $$ > "$HOME/pid.new"
/bin/mv "$HOME/pid.new" "$HOME/pid"
while :; do
  [ -e "$HOME/more" ] && echo '{"type":"assistant","message":{"content":[{"type":"text","text":"more"}]}}'
  /bin/sleep 0.05
done
"""


def until(done, what):
    end = time.monotonic() + LIMIT
    while not (result := done()):
        if time.monotonic() > end:
            raise AssertionError(f"timed out waiting for {what}")
        time.sleep(0.005)
    return result


def alive(pid):
    """Whether the process runs. One that was killed but not collected yet doesn't."""
    try:
        state = Path(f"/proc/{pid}/stat").read_text().rpartition(") ")[2]
    except OSError:
        return False
    return state[:1] not in ("Z", "X")


def shell_code(process):
    """How the program ended, as a shell shows it."""
    code = process.wait(LIMIT)
    return 128 - code if code < 0 else code


class Case(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)
        self.agents = set()  # every one that was seen, to end what a failed test leaves
        self.project, self.tools = self.home / "project", self.home / "tools"
        self.project.mkdir()
        self.tools.mkdir()
        agent = self.tools / "claude"
        agent.write_text(AGENT)
        agent.chmod(0o755)
        self.env = {
            "HOME": str(self.home),
            "PATH": str(self.tools),
            "TMPDIR": str(self.home),
            "TERM": "xterm",
            "DBUS_SESSION_BUS_ADDRESS": f"unix:path={self.home}/no-such-bus",
            "HTTPS_PROXY": "http://127.0.0.1:1",
        }

    def start(self, args, config=None, wrap=(), **streams):
        if config:
            (self.project / "orchestra.json").write_text(json.dumps(config))
        streams = {"stdin": subprocess.PIPE, "stdout": subprocess.PIPE, "stderr": subprocess.PIPE} | streams
        process = subprocess.Popen([*wrap, PROGRAM, *args], cwd=self.project, env=self.env, **streams)
        late = threading.Timer(3 * LIMIT, process.kill)
        late.start()

        def stop():
            late.cancel()
            self.agent()
            process.kill()
            process.wait()
            for stream in (process.stdin, process.stdout, process.stderr):
                try:
                    if stream:
                        stream.close()
                except OSError:
                    pass  # its reader is gone
            for pid in self.agents:
                if alive(pid):
                    group = os.getpgid(pid)
                    if group == os.getpgrp():  # never this test itself
                        os.kill(pid, signal.SIGKILL)
                    else:
                        os.killpg(group, signal.SIGKILL)

        self.addCleanup(stop)
        return process

    def agent(self):
        """The process id of the agent or the Verify command, or 0."""
        try:
            pid = int((self.home / "pid").read_text())
        except (OSError, ValueError):
            return 0
        self.agents.add(pid)
        return pid

    def wait_for_agent(self):
        return until(self.agent, "the agent")

    def assert_ends(self, process, code):
        """The program ended with this code, soon, and what it had started is gone."""
        began = time.monotonic()
        self.assertEqual(shell_code(process), code)
        self.assertLess(time.monotonic() - began, LIMIT / 2)
        if pid := self.agent():
            self.assertFalse(alive(pid), "the agent still runs")


def discard(stream):
    threading.Thread(target=lambda: [None for _ in iter(lambda: stream.read1(4096), b"")], daemon=True).start()


ENDING = (signal.SIGTERM, signal.SIGHUP, signal.SIGQUIT)


class SignalsStopWhatIsRunning(Case):
    """Closing the terminal, `kill`, or shutting down must not leave an agent at work."""

    def each(self, start, code, signals=ENDING):
        for number in signals:
            with self.subTest(signal=number.name):
                (self.home / "pid").unlink(missing_ok=True)
                process = start()
                process.send_signal(number)
                self.assert_ends(process, code(number))

    def test_one_turn(self):
        def start():
            process = self.start(["chat", "-a", "claude", "hi"])
            discard(process.stdout)
            self.wait_for_agent()
            return process

        self.each(start, lambda number: 128 + number)

    def test_a_turn_in_a_conversation(self):
        def start():
            process = self.start(["chat", "-a", "claude"])
            discard(process.stdout)
            process.stdin.write(b"hi\n")
            process.stdin.flush()
            self.wait_for_agent()
            return process

        self.each(start, lambda number: 128 + number)

    def test_the_prompt(self):
        def start():
            process = self.start(["chat", "-a", "claude"])
            seen = b""
            while b">" not in seen:
                seen += process.stdout.read1(4096) or self.fail("no prompt")
            discard(process.stdout)
            return process

        self.each(start, lambda number: 128 + number)

    def test_a_blocked_prompt(self):
        def fill(stream):
            try:
                stream.write(b"/session\n" * 20000)  # the answers fill the pipe
            except (OSError, ValueError):
                pass  # the program ended

        def start():
            process = self.start(["chat", "-a", "claude"], bufsize=0)
            threading.Thread(target=fill, args=(process.stdin,), daemon=True).start()
            time.sleep(0.5)
            return process

        self.each(start, lambda number: 128 + number)

    def serve(self, config=None):
        process = self.start(["serve", "--data-dir", str(self.home / f"data-{time.monotonic_ns()}")], config)
        lines = [process.stdout.readline().decode() for _ in range(3)]
        api = lines[0].removeprefix("Orchestra API: ").strip() + "/api"
        auth = lines[1].removeprefix("Authorization: ").strip()
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

        def post(path, body):
            request = urllib.request.Request(api + path, json.dumps(body).encode(), {"Authorization": auth, "Content-Type": "application/json"})
            with opener.open(request, timeout=LIMIT) as answer:
                return json.load(answer)

        project = post("/projects", {"path": str(self.project)})["id"]
        session = post(f"/projects/{project}/sessions", {"player": "claude"})["id"]
        return process, lambda path, body: post(f"/sessions/{session}{path}", body)

    def test_a_servers_turn(self):
        def start():
            process, post = self.serve()
            post("/messages", {"prompt": "hi"})
            self.wait_for_agent()
            process.stdout.close()  # as after Ctrl+C in `serve | tee log`
            return process

        self.each(start, lambda _: 0, (*ENDING, signal.SIGINT))

    def test_a_servers_verify(self):
        def start():
            process, post = self.serve({"pipeline": {"verify_command": "claude"}})
            post("/review", {"action": "verify"})
            self.wait_for_agent()
            return process

        self.each(start, lambda _: 0)

    def test_the_daemons_verify(self):
        def start():
            for old in (self.project / ".orchestra").glob("*"):
                old.unlink()
            process = self.start(["start", "--interval", "0.05"], {"pipeline": {"verify_command": "claude"}})
            process.stdout.readline()
            discard(process.stdout)
            until((self.project / ".orchestra" / "daemon_cursor.json").exists, "the daemon")
            for args in (["claim", "T-1", "--agent", "a"], ["release", "--agent", "a", "--status", "complete"]):
                subprocess.run([PROGRAM, *args], cwd=self.project, env=self.env, check=True, capture_output=True)
            self.wait_for_agent()
            return process

        self.each(start, lambda _: 0)

    def test_ctrl_c_stops_one_turn(self):
        process = self.start(["chat", "-a", "claude", "hi"])
        discard(process.stdout)
        self.wait_for_agent()
        process.send_signal(signal.SIGINT)
        self.assert_ends(process, 130)

    def test_a_closed_output_stops_the_agent(self):
        """`chat | head`: the next write finds nobody."""
        process = self.start(["chat", "-a", "claude", "hi"])
        self.wait_for_agent()
        process.stdout.close()
        (self.home / "more").touch()
        self.assert_ends(process, 141)

    def test_nohup_still_works(self):
        process = self.start(["chat", "-a", "claude", "hi"], wrap=("/bin/sh", "-c", 'trap "" HUP; exec "$0" "$@"'))
        discard(process.stdout)
        pid = self.wait_for_agent()
        process.send_signal(signal.SIGHUP)
        time.sleep(0.3)
        self.assertTrue(alive(pid), "the hangup stopped the agent")
        process.send_signal(signal.SIGTERM)
        self.assert_ends(process, 143)

    def test_other_ignored_signals_still_stop_the_agent(self):
        """A script starts its background jobs with SIGQUIT ignored."""

        def start():
            process = self.start(["chat", "-a", "claude", "hi"], wrap=("/bin/sh", "-c", 'trap "" TERM QUIT; exec "$0" "$@"'))
            discard(process.stdout)
            self.wait_for_agent()
            return process

        self.each(start, lambda number: 128 + number, (signal.SIGTERM, signal.SIGQUIT))


class Terminal:
    """A terminal: what a user sees and types on (`user`), and the program's end (`line`)."""

    def __init__(self, case):
        self.user, self.line = pty.openpty()
        self.open = {self.user, self.line}
        self.seen = b""
        case.addCleanup(lambda: [self.close(fd) for fd in list(self.open)])

    def close(self, fd):
        if fd in self.open:
            self.open.remove(fd)
            os.close(fd)

    def screen(self, wait=0.0):
        while select.select([self.user], [], [], wait)[0]:
            try:
                more = os.read(self.user, 4096)
            except OSError as err:
                if err.errno != errno.EIO:
                    raise
                break
            if not more:
                break
            self.seen += more
        return self.seen.decode(errors="replace")

    def shows(self, text, after=0):
        until(lambda: text in self.screen()[after:], f"{text!r}, the screen shows {self.screen()!r}")

    def types(self, text):
        os.write(self.user, text if isinstance(text, bytes) else text.encode())

    def settings(self):
        return termios.tcgetattr(self.line)

    def input_left(self):
        """How many bytes a shell would read next. A line without its end isn't counted, so
        this ends it."""
        self.types("=\n")
        until(lambda: "=" in self.screen(), "the terminal")
        count = struct.unpack("i", fcntl.ioctl(self.line, termios.FIONREAD, b"\0" * 4))[0]
        return count - len("=\n")

    def streams(self):
        def own():  # the program's controlling terminal, so Ctrl+C and hangups reach it
            os.setsid()
            fcntl.ioctl(self.line, termios.TIOCSCTTY, 0)

        return {"stdin": self.line, "stdout": self.line, "stderr": self.line, "preexec_fn": own}


class TypingTheKey(Case):
    """The key is never shown, and never saved by accident. No keyring is there, so a key that
    would be saved ends in "Unable to save"."""

    def result(self, types, early="", number=None, waits=True):
        terminal = Terminal(self)
        before = terminal.settings()
        if early:
            terminal.types(early)
            time.sleep(0.1)
        process = self.start(["openrouter-key"], **terminal.streams())
        terminal.shows(PROMPT)
        if not waits:
            os.set_blocking(terminal.line, False)
            time.sleep(0.1)
        terminal.types(types)
        if number:
            time.sleep(0.1)  # the terminal takes the text in on its own
            process.send_signal(number)
        code = shell_code(process)
        self.assertEqual(terminal.settings(), before, "the terminal isn't as before")
        self.assertEqual(terminal.input_left(), 0, "a shell would run what was typed")
        screen = terminal.screen(0.05)
        self.assertNotIn("made-up", screen)
        self.assertNotIn("sk-", screen)
        return code, screen

    def test_what_is_typed(self):
        unsaved, refused, cancelled = (2, "Unable to save"), (2, "no whitespace"), (130, "")
        for name, want, args in (
            ("a key", unsaved, {"types": SECRET + "\n"}),
            ("a terminal that doesn't wait", unsaved, {"types": SECRET + "\n", "waits": False}),
            ("an edited key", unsaved, {"types": SECRET + " \x7f\n"}),  # with the space it is refused
            ("only the first line", unsaved, {"types": SECRET + "\nmore\nand more"}),
            ("a key with a space", refused, {"types": SECRET + " x\n"}),
            ("nothing", refused, {"types": "\n"}),
            ("bytes that aren't text", unsaved, {"types": SECRET.encode() + b"\xff\n"}),
            ("typed before the prompt", unsaved, {"types": SECRET + "\n", "early": "has space\nmore"}),
            ("Ctrl+C", cancelled, {"types": "\x03"}),
            ("Ctrl+C after a key", cancelled, {"types": SECRET + "\x03"}),
            ("Ctrl+D", cancelled, {"types": "\x04"}),
            ("Ctrl+D after a key", unsaved, {"types": SECRET + "\x04\x04"}),
            ("Ctrl+Z after a key", cancelled, {"types": SECRET + "\x1a"}),
            ("Ctrl+\\ after a key", cancelled, {"types": SECRET + "\x1c"}),
            ("terminated", cancelled, {"types": SECRET, "number": signal.SIGTERM}),
            ("hung up", cancelled, {"types": SECRET, "number": signal.SIGHUP}),
            ("stopped", cancelled, {"types": SECRET, "number": signal.SIGTSTP}),
            ("going on after a stop", cancelled, {"types": SECRET, "number": signal.SIGCONT}),
        ):
            with self.subTest(name):
                code, screen = self.result(**args)
                self.assertEqual(code, want[0], screen)
                self.assertIn(want[1], screen)

    def keyring(self):
        """A keyring that never answers: a socket of the test."""
        bus = socket.socket(socket.AF_UNIX)
        self.addCleanup(bus.close)
        path = self.home / f"bus-{time.monotonic_ns()}"
        bus.bind(str(path))
        bus.listen()
        self.env["DBUS_SESSION_BUS_ADDRESS"] = f"unix:path={path}"
        return bus

    def asked(self, bus, wait):
        bus.settimeout(wait)
        try:
            return bus.accept()[0]
        except TimeoutError:
            return None

    def test_ctrl_c_ends_a_keyring_that_hangs(self):
        bus, terminal = self.keyring(), Terminal(self)
        process = self.start(["openrouter-key"], **terminal.streams())
        terminal.shows(PROMPT)
        terminal.types(SECRET + "\n")
        with self.asked(bus, LIMIT):
            terminal.types("\x03")
            self.assertEqual(shell_code(process), 130)

    def test_a_key_pasted_again_while_saving_is_dropped(self):
        bus, terminal = self.keyring(), Terminal(self)
        process = self.start(["openrouter-key"], **terminal.streams())
        terminal.shows(PROMPT)
        terminal.types(SECRET + "\n")
        with self.asked(bus, LIMIT):
            terminal.types("again\n")
            time.sleep(0.2)
        self.assertEqual(shell_code(process), 2)
        self.assertEqual(terminal.input_left(), 0)
        self.assertIn("Unable to save", terminal.screen())

    def test_a_hangup_does_not_save_a_part_of_the_key(self):
        for _ in range(10):  # the end of the input and the signal race
            bus, terminal = self.keyring(), Terminal(self)
            streams = terminal.streams() | {"stdout": subprocess.PIPE, "stderr": subprocess.STDOUT}
            process = self.start(["openrouter-key"], **streams)
            self.assertEqual(process.stdout.read(len(PROMPT)).decode(), PROMPT)
            terminal.types("sk-half\x04")  # Ctrl+D hands over what was typed so far
            time.sleep(0.05)
            terminal.close(terminal.user)
            self.assertIn(shell_code(process), (129, 130))
            self.assertIsNone(self.asked(bus, 0.01), "a part of the key would be saved")

    def test_a_paste_with_ctrl_c_saves_nothing(self):
        for end in ("\x03", "\x1a", "\x1c"):
            with self.subTest(end=end):
                bus, terminal = self.keyring(), Terminal(self)
                process = self.start(["openrouter-key"], **terminal.streams())
                terminal.shows(PROMPT)
                terminal.types("sk-half" + end + "rest\n")  # one paste
                self.assertIsNone(self.asked(bus, 0.3), "what was typed after it would be saved")
                self.assertEqual(shell_code(process), 130)

    def test_a_reader_that_is_gone_leaves_the_echo_on(self):
        """`openrouter-key | tee log`: Ctrl+C ends tee too."""
        for early in (True, False):
            with self.subTest(before_the_prompt=early):
                terminal = Terminal(self)
                before = terminal.settings()
                reader, writer = os.pipe()
                if early:
                    os.close(reader)
                process = self.start(["openrouter-key"], **(terminal.streams() | {"stdout": writer}))
                os.close(writer)
                if not early:
                    self.assertEqual(os.read(reader, len(PROMPT)).decode(), PROMPT)
                    os.close(reader)
                    process.send_signal(signal.SIGINT)
                self.assertEqual(shell_code(process), 130)
                self.assertEqual(terminal.settings(), before)


class ChatOnATerminal(Case):
    def test_ctrl_c_stops_the_turn_and_then_the_chat(self):
        terminal = Terminal(self)
        process = self.start(["chat", "-a", "claude"], **terminal.streams())
        terminal.shows("\n> ")
        for _ in range(2):
            (self.home / "pid").unlink(missing_ok=True)
            at = len(terminal.screen())
            terminal.types("hi\n")
            pid = self.wait_for_agent()
            terminal.types("\x03")
            terminal.shows("[stopped]", at)
            until(lambda: not alive(pid), "the agent's end")
            terminal.shows("\n> ", terminal.screen().index("[stopped]", at))
        terminal.types("\x03")
        self.assert_ends(process, 0)

    def test_the_end_of_the_input(self):
        terminal = Terminal(self)
        process = self.start(["chat", "-a", "claude"], **terminal.streams())
        terminal.shows("\n> ")
        terminal.types("\x04")
        self.assert_ends(process, 0)


if __name__ == "__main__":
    unittest.main()
