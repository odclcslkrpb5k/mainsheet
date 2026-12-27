"""The part of tools/ps-truth that runs in the container: the list on stdin, the differences on stdout."""
import subprocess, sys
from concurrent.futures import ThreadPoolExecutor

# Writes the stack as Machine::shown does.
SHOW = rb"""
/@hex (0123456789abcdef) def
/@byte { dup 32 lt 1 index 126 gt or {
    dup 10 eq {pop (\\n)}{dup 9 eq {pop (\\t)}{dup 13 eq {pop (\\r)}{
      (\\x) print dup 16 idiv @hex exch 1 getinterval print 16 mod @hex exch 1 getinterval} ifelse} ifelse} ifelse print
  }{ dup 39 eq 1 index 34 eq or 1 index 92 eq or {(\\) print} if 1 string dup 0 4 -1 roll put print} ifelse} bind def
/@text {{@byte} forall} bind def
/@show { dup type
  dup /nametype eq {pop dup xcheck not {(/) print} if 200 string cvs @text}{
  dup /operatortype eq {pop (--) print 200 string cvs print (--) print}{
  dup /stringtype eq {pop (\() print @text (\)) print}{
  dup /arraytype eq 1 index /packedarraytype eq or {pop dup xcheck dup {({)}{([)} ifelse print exch
     dup rcheck {true exch {exch not {( ) print} if @show false} forall pop}{pop (?) print} ifelse {(})}{(])} ifelse print}{
  dup /dicttype eq {pop (dict:) print length 20 string cvs print}{
  dup /nulltype eq {pop pop (null) print}{
  dup /marktype eq {pop pop (mark) print}{
  dup /filetype eq {pop pop (file) print}{
  dup /savetype eq {pop pop (save) print}{
  pop 200 string cvs print
  } ifelse} ifelse} ifelse} ifelse} ifelse} ifelse} ifelse} ifelse} ifelse } bind def
/@all { count {count 1 sub index @show ( ) print count 1 sub 1 roll} pop } def
"""

def run(program):
    body = SHOW + b"\n/@f (/tmp/x) def\n"
    name = f"/tmp/{abs(hash(program))}.ps"
    with open(name, "wb") as f:
        f.write(program)
    head = SHOW + b"""
{ (%s) run } stopped { $error /newerror get {(!) $error /errorname get 100 string cvs}{(!) (stop)} ifelse }{() ()} ifelse
/@e exch def /@m exch def
count array astore {@show ( ) print} forall @m print @e print
""" % name.encode()
    try:
        r = subprocess.run(["gs", "-q", "-dSAFER", f"--permit-file-read={name}", "-dBATCH", "-dNOPAUSE", "-dNODISPLAY", "-c", head.decode("latin-1")],
                           capture_output=True, stdin=subprocess.DEVNULL, timeout=8)
    except subprocess.TimeoutExpired:
        return "(does not end)"
    return r.stdout.decode("latin-1").strip()

items, program, head = [], "", True
for line in sys.stdin.read().split("\n"):
    if line.startswith("---"):
        head = False
    elif not head and line:
        program += line + "\n"
        if "==>" in program:
            text, expected = program.rsplit("==>", 1)
            items.append((text[:-1] if text.endswith(" ") else text, expected.strip()))
            program = ""
with ThreadPoolExecutor(8) as pool:
    got = list(pool.map(lambda i: run(i[0].encode("latin-1")), items))


def same(expected, given):
    # In this wrapper an error costs Ghostscript's stack its last operand.
    if expected == given:
        return True
    operands, mark, error = expected.rpartition("!")
    fewer = " ".join(operands.split(" ")[:-2])
    return bool(mark) and f"{fewer} !{error}".strip() == given


differ = [(t, e, g) for (t, e), g in zip(items, got) if not same(e, g)]
for text, expected, given in differ:
    print(f"{text}\n   Ghostscript: {given}\n   the list:    {expected}")
print(f"{len(items)} programs, {len(differ)} differ")
