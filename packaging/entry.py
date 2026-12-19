"""PyInstaller entry point.

On Windows the app is built without a console window (a black window confuses people and closing it stops the server).
So here: no arguments -> log to a file in the config folder; command-line use -> attach to the parent console so
`evbt.exe --show-token` still prints; a fatal start error -> a message box that names the log file.
"""
import os
import sys
import traceback
from pathlib import Path


def _attach_console():
    """Best effort: send stdout/stderr of a windowed exe to the console it was started from."""
    if sys.platform != "win32" or (sys.stdout is not None and sys.stderr is not None):
        return
    try:
        import ctypes
        if not ctypes.windll.kernel32.AttachConsole(-1):    # ATTACH_PARENT_PROCESS
            return
        if sys.stdout is None:
            sys.stdout = open("CONOUT$", "w", encoding="utf-8")
        if sys.stderr is None:
            sys.stderr = open("CONOUT$", "w", encoding="utf-8")
    except Exception:
        pass


def _message_box(text):
    try:
        import ctypes
        ctypes.windll.user32.MessageBoxW(None, text, "EV Speaker Control", 0x10)    # MB_ICONERROR
    except Exception:
        pass


def run():
    from evbt.api import main
    from evbt.svc import log_path
    argv = sys.argv[1:]
    windowed = getattr(sys, "frozen", False) and sys.platform == "win32"
    log = None
    if windowed:
        _attach_console()
        if sys.stdout is None:
            sys.stdout = open(os.devnull, "w")
        if sys.stderr is None:
            sys.stderr = open(os.devnull, "w")
        # Log to a file unless the user is at a console (or already chose a file): there is nowhere else to look.
        # Only server invocations get the option: service commands forward their arguments to a parser that rejects it.
        # Same parser rules as the server (abbreviations, last option wins), so the error paths name the file it uses.
        import argparse
        lp = argparse.ArgumentParser(add_help=False)
        lp.add_argument("--log-file", type=Path)
        try:
            log = lp.parse_known_args(argv)[0].log_file
        except SystemExit:
            log = None
        if log is None and (not argv or not sys.stdout.isatty()) and argv[:1] != ["service"] and \
                "--show-token" not in argv and "--check-imports" not in argv:
            log = log_path()
            argv += ["--log-file", str(log)]
    try:
        main(argv)
    except SystemExit as e:
        if windowed and e.code not in (None, 0):
            _message_box(f"EV Speaker Control stopped: {e.code}" + (f"\n\nLog file: {log}" if log else ""))
        raise
    except BaseException:
        if windowed:
            try:
                if log:
                    log.parent.mkdir(parents=True, exist_ok=True)
                    with open(log, "a", encoding="utf-8") as f:
                        f.write(traceback.format_exc())
            except Exception:
                pass
            _message_box("EV Speaker Control could not start.\n\n" + traceback.format_exc().strip().splitlines()[-1]
                         + (f"\n\nLog file: {log}" if log else ""))
        raise


if __name__ == "__main__":
    run()
