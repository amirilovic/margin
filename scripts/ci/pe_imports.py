#!/usr/bin/env python3
"""Prints the subsystem and the imported DLLs of Windows executables, one line each.

    pe_imports.py <exe>...

Output per file: `<path>: subsystem=<gui|console|other> imports=<dll,dll,...>`, with DLL names in
lower case, load-time and delay-load imports both. Reads the PE headers directly, so it runs on
the Mac, on a Windows runner and in the install script alike. Exit 2 on a file that is not a PE.
"""
import struct
import sys


def rva_to_offset(sections, rva):
    for va, vsize, raw_ptr, raw_size in sections:
        if va <= rva < va + max(vsize, raw_size):
            return rva - va + raw_ptr
    return None


def cstr(data, off):
    end = data.index(b"\0", off)
    return data[off:end].decode("ascii", "replace").lower()


def read_pe(path):
    with open(path, "rb") as f:
        data = f.read()
    if data[:2] != b"MZ":
        raise ValueError("not a PE file")
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe : pe + 4] != b"PE\0\0":
        raise ValueError("not a PE file")
    nsec, = struct.unpack_from("<H", data, pe + 6)
    opt_size, = struct.unpack_from("<H", data, pe + 20)
    opt = pe + 24
    magic, = struct.unpack_from("<H", data, opt)
    subsystem, = struct.unpack_from("<H", data, opt + 68)
    dirs = opt + (112 if magic == 0x20B else 96)
    sec_off = opt + opt_size
    sections = []
    for i in range(nsec):
        base = sec_off + 40 * i
        vsize, va, raw_size, raw_ptr = struct.unpack_from("<IIII", data, base + 8)
        sections.append((va, vsize, raw_ptr, raw_size))
    names = set()
    # Import table (entry 1): 20-byte descriptors, name RVA at +12.
    # Delay-load table (entry 13): 32-byte descriptors, name RVA at +4.
    for index, size, name_at in ((1, 20, 12), (13, 32, 4)):
        rva, _ = struct.unpack_from("<II", data, dirs + 8 * index)
        if rva == 0:
            continue
        off = rva_to_offset(sections, rva)
        while off is not None:
            desc = data[off : off + size]
            if len(desc) < size or desc == b"\0" * size:
                break
            name_rva, = struct.unpack_from("<I", desc, name_at)
            name_off = rva_to_offset(sections, name_rva)
            if name_off is not None:
                names.add(cstr(data, name_off))
            off += size
    kind = {2: "gui", 3: "console"}.get(subsystem, "other")
    return kind, sorted(names)


def main(paths):
    status = 0
    for path in paths:
        try:
            kind, names = read_pe(path)
        except (OSError, ValueError, struct.error) as err:
            print(f"{path}: {err}", file=sys.stderr)
            status = 2
            continue
        print(f"{path}: subsystem={kind} imports={','.join(names)}")
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
