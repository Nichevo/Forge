"""Forge's Python prompt helper, for the Code page.

Run as `python -i forge_prompt.py --dir DIR [--cell N] [FILE ARGS...]`. It
runs FILE (or cell N) in __main__, so the prompt that follows has its
variables, defines `_cell(n)` to run later cells written to DIR, and keeps
DIR/vars.json up to date for the Variables panel. Errors show the file's
own lines, not this helper's.

Forge writes this file again each time a prompt starts: don't edit it.
"""


_FORGE_MPL = """# Written by Forge: matplotlib charts saved for the Code page.
import os
import matplotlib.pyplot as _plt
from matplotlib.backends.backend_agg import FigureCanvasAgg as FigureCanvas
from matplotlib.backend_bases import FigureManagerBase as FigureManager

_PLOTS = @PLOTS@
_count = [len(os.listdir(_PLOTS)) if os.path.isdir(_PLOTS) else 0]


def draw_if_interactive(*args, **kwargs):
    pass


def show(*args, **kwargs):
    os.makedirs(_PLOTS, exist_ok=True)
    for num in _plt.get_fignums():
        _count[0] += 1
        _plt.figure(num).savefig(os.path.join(_PLOTS, "plot-%04d.png" % _count[0]), dpi=110, bbox_inches="tight")
    _plt.close("all")
"""


def _forge_setup():
    import builtins
    import json
    import os
    import reprlib
    import sys
    import threading
    import time
    import traceback
    import types

    args = sys.argv[1:]
    folder = None
    first_cell = None
    target = None
    debug = False
    rest = []
    i = 0
    while i < len(args):
        a = args[i]
        if a == "--dir" and i + 1 < len(args):
            folder = args[i + 1]
            i += 2
        elif a == "--debug":
            debug = True
            i += 1
        elif a == "--cell" and i + 1 < len(args):
            first_cell = int(args[i + 1])
            i += 2
        else:
            target = a
            rest = args[i + 1 :]
            break
    main = sys.modules["__main__"].__dict__

    def show_error(e):
        # Skip this helper's own frames (and the debugger's): start at the
        # user's code.
        tb = e.__traceback__.tb_next if e.__traceback__ is not None else None
        while tb is not None and os.path.basename(tb.tb_frame.f_code.co_filename) == "bdb.py":
            tb = tb.tb_next
        traceback.print_exception(type(e), e, tb)

    def run_code(source, filename):
        try:
            exec(compile(source, filename, "exec"), main)
        except SystemExit:
            pass
        except BaseException as e:  # noqa: BLE001 - shown, then the prompt carries on
            show_error(e)

    def cell(n):
        """Run cell n that the Code page wrote, keeping variables."""
        path = os.path.join(folder, "cell-%d.py" % int(n))
        with open(path, encoding="utf-8") as f:
            head = f.readline()
            code = f.read()
        # "# forge-cell <line> <file>": pad so errors give the file's own lines.
        parts = head.strip().split(" ", 3)
        line = int(parts[2]) if len(parts) > 2 and parts[2].isdigit() else 1
        filename = parts[3] if len(parts) > 3 else "<cell>"
        run_code("\n" * (line - 1) + code, filename)

    builtins._cell = cell

    def debug_code(source, path):
        """Run the file under a small debugger the Code page drives:
        stop.json says where it stopped, cmd-<n>.txt says what next."""
        import bdb

        stop_file = os.path.join(folder, "stop.json")
        breaks_file = os.path.join(folder, "breaks.json")

        def write_stop(state):
            tmp = stop_file + ".tmp"
            with open(tmp, "w", encoding="utf-8") as f:
                json.dump(state, f)
            os.replace(tmp, stop_file)

        class Debugger(bdb.Bdb):
            def __init__(self):
                super().__init__()
                self.seq = 0
                self.first = True

            def load_breaks(self):
                self.clear_all_breaks()
                try:
                    with open(breaks_file, encoding="utf-8") as f:
                        wanted = json.load(f)
                except Exception:  # noqa: BLE001 - no breakpoints yet
                    wanted = {}
                for file, lines in wanted.items():
                    for line in lines:
                        self.set_break(self.canonic(file), int(line))

            def user_line(self, frame):
                if self.first:
                    self.first = False
                    if not self.break_here(frame):
                        self.set_continue()
                        return
                self.pause(frame, "breakpoint" if self.break_here(frame) else "step")

            def pause(self, frame, why, after=True):
                self.seq += 1
                stack = []
                f = frame
                while f is not None and len(stack) < 40:
                    name = f.f_code.co_filename
                    if name == bdb.__file__ or os.path.basename(name) in ("bdb.py", "forge_prompt.py"):
                        break
                    if name != "<string>" and not name.startswith("<frozen"):
                        stack.append({"file": f.f_code.co_filename, "line": f.f_lineno, "name": f.f_code.co_name})
                    f = f.f_back
                names = [k for k in list(frame.f_locals.keys()) if not k.startswith("__")]
                rows = []
                for k in sorted(names)[:200]:
                    v = frame.f_locals.get(k)
                    if isinstance(v, types.ModuleType):
                        continue
                    row = describe(v)
                    row["name"] = k
                    rows.append(row)
                write_stop({"seq": self.seq, "file": frame.f_code.co_filename, "line": frame.f_lineno, "why": why, "stack": stack, "locals": rows})
                cmd_file = os.path.join(folder, "cmd-%d.txt" % self.seq)
                while not os.path.exists(cmd_file):
                    time.sleep(0.1)
                with open(cmd_file, encoding="utf-8") as f:
                    cmd = f.read().strip()
                if not after:
                    return
                self.load_breaks()
                write_stop({"running": True, "seq": self.seq})
                if cmd == "next":
                    self.set_next(frame)
                elif cmd == "step":
                    self.set_step()
                elif cmd == "out":
                    self.set_return(frame)
                elif cmd == "stop":
                    self.set_quit()
                else:
                    self.set_continue()

        dbg = Debugger()
        dbg.load_breaks()
        write_stop({"running": True, "seq": 0})
        try:
            dbg.run(compile(source, path, "exec"), main)
        except bdb.BdbQuit:
            print("Stopped. The prompt keeps the variables so far.")
        except SystemExit:
            pass
        except BaseException as e:  # noqa: BLE001 - shown, then the prompt carries on
            show_error(e)
            # Stop where it went wrong, so you can look at the variables
            # there; any step then ends the run.
            tb, where = e.__traceback__, None
            while tb is not None:
                if os.path.basename(tb.tb_frame.f_code.co_filename) not in ("bdb.py", "forge_prompt.py"):
                    where = tb.tb_frame
                tb = tb.tb_next
            if where is not None:
                dbg.pause(where, "error: %s: %s" % (type(e).__name__, e), after=False)
        finally:
            write_stop({"done": True, "seq": dbg.seq})

    short = reprlib.Repr()
    short.maxstring = 80
    short.maxother = 80
    short.maxlist = 8
    short.maxdict = 8
    plain = (int, float, complex, bool, str, bytes, list, tuple, dict, set, frozenset, type(None))

    def describe(value):
        kind = type(value).__name__
        size = ""
        try:
            shape = getattr(value, "shape", None)
            if isinstance(shape, tuple):
                size = " x ".join(str(s) for s in shape)
            elif isinstance(value, (list, tuple, dict, set, frozenset, str, bytes)):
                size = str(len(value))
        except Exception:  # noqa: BLE001
            pass
        if isinstance(value, plain):
            try:
                text = short.repr(value)
            except Exception:  # noqa: BLE001
                text = "?"
        elif isinstance(value, (types.FunctionType, type)):
            text = getattr(value, "__qualname__", kind)
        else:
            # Only the type for other objects: their repr could be slow or
            # change something while your code runs.
            dtype = getattr(value, "dtype", None)
            text = "%s%s" % (type(value).__module__ + "." + kind, " (%s)" % dtype if dtype is not None else "")
        return {"kind": kind, "size": size, "value": text}

    def watch():
        last = None
        out = os.path.join(folder, "vars.json")
        while True:
            time.sleep(1.0)
            try:
                names = sorted(k for k in list(main.keys()) if not k.startswith("_"))
                rows = []
                for k in names[:300]:
                    v = main.get(k)
                    if isinstance(v, types.ModuleType):
                        continue
                    row = describe(v)
                    row["name"] = k
                    rows.append(row)
                text = json.dumps({"vars": rows, "more": len(names) > 300})
                if text != last:
                    tmp = out + ".tmp"
                    with open(tmp, "w", encoding="utf-8") as f:
                        f.write(text)
                    os.replace(tmp, out)
                    last = text
            except Exception:  # noqa: BLE001 - try again next second
                pass

    if folder:
        threading.Thread(target=watch, name="forge-vars", daemon=True).start()
        # matplotlib charts go to DIR/plots for the Code page to show,
        # instead of a window (unless you picked a backend yourself).
        if "MPLBACKEND" not in os.environ:
            plots = os.path.join(folder, "plots")
            lib = os.path.join(folder, "mpl")
            os.makedirs(lib, exist_ok=True)
            with open(os.path.join(lib, "forge_mpl.py"), "w", encoding="utf-8") as f:
                f.write(_FORGE_MPL.replace("@PLOTS@", repr(plots)))
            sys.path.append(lib)
            os.environ["MPLBACKEND"] = "module://forge_mpl"
    if target:
        path = os.path.abspath(target)
        sys.argv = [target] + rest
        sys.path.insert(0, os.path.dirname(path))
        main["__file__"] = path
        with open(path, "rb") as f:
            source = f.read()
        started = time.time()
        if debug and folder:
            debug_code(source, path)
        else:
            run_code(source, path)
        if folder:
            # The file is done; the prompt stays. The Code page says how
            # long the file took.
            with open(os.path.join(folder, "ran.json"), "w", encoding="utf-8") as f:
                json.dump({"seconds": round(time.time() - started, 2)}, f)
    elif first_cell is not None:
        sys.argv = [""]
        cell(first_cell)
    else:
        sys.argv = [""]


_forge_setup()
del _forge_setup, _FORGE_MPL
