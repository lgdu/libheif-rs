# SPDX-License-Identifier: LGPL-3.0-or-later
"""Index the installed headers, including the separately gated experimental API."""
import re
import subprocess
import tempfile
from pathlib import Path

from catalog import API, VERSION, Row, api_row, compact, loc
from configuration import option_field, runtime_defaults


def public_headers(data):
    names = set(re.findall(r'api/libheif/(heif\w*\.h)\b', data["libheif/CMakeLists.txt"]))
    names.add("heif_version.h")
    return names


def declarations(directory, names):
    from clang import cindex as ci

    includes = "#include <libheif/heif.h>\n" + "".join(
        f"#include <libheif/{name}>\n" for name in sorted(names - {"heif.h"}))
    gcc = subprocess.check_output(["gcc", "-print-file-name=include"], text=True).strip()
    args = ["-xc++", "-std=c++17", "-DHEIF_ENABLE_EXPERIMENTAL_FEATURES=1",
            "-I" + str(directory.parent), "-isystem", gcc]
    unit = ci.Index.create().parse("index.cc", args=args, unsaved_files=[("index.cc", includes)],
                                   options=ci.TranslationUnit.PARSE_SKIP_FUNCTION_BODIES)
    errors = [str(d) for d in unit.diagnostics if d.severity >= ci.Diagnostic.Error]
    if errors:
        raise ValueError("\n".join(errors))

    def walk(parent):
        for c in parent.get_children():
            if not c.location.file or Path(c.location.file.name).parent != directory:
                continue
            yield c
            if c.kind.name in ("LINKAGE_SPEC", "UNEXPOSED_DECL", "CLASS_DECL", "ENUM_DECL",
                               "STRUCT_DECL", "UNION_DECL", "NAMESPACE"):
                yield from walk(c)

    return list(walk(unit.cursor))


def headers(data, tables):
    names = public_headers(data)
    defaults = runtime_defaults(data)
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp) / "libheif"
        folder.mkdir()
        for name in sorted(names):
            src = API + name + (".in" if name == "heif_version.h" else "")
            body = data[src]
            if name == "heif_version.h":
                for part, value in zip(["MAJOR", "MINOR", "PATCH"], VERSION.split(".")):
                    body = body.replace(f"@PROJECT_VERSION_{part}@", value)
            (folder / name).write_text(body)
            for macro in re.finditer(r"^#define[ \t]+(\w+)(.*(?:\\\n.*)*)", body, re.M):
                key = macro[1]
                if key.endswith("_H") or key == "LIBHEIF_API":
                    continue
                detail = macro[0].rstrip("\\").strip()
                if "$" in detail or "@PLUGIN_DIRECTORY@" in detail:
                    detail = key + " 由构建配置决定"
                if key == "HEIF_WARN_OR_FAIL":
                    detail = "插件错误处理宏"
                tables["types"].append(api_row("C 宏", name[:-2].removeprefix("heif_"), key,
                                                detail, loc(src, body.count("\n", 0, macro.start())+1)))
        cursors = declarations(folder, names)

    # A typedef and its tag often denote the same public type. Keep the
    # defining declaration in preference to its forward declarations.
    types = {}
    members = {c.type.get_declaration().location.line: c.spelling for c in cursors
               if c.kind.name == "FIELD_DECL" and c.type.spelling.startswith("struct (unnamed")}
    for c in cursors:
        file = Path(c.location.file.name).name
        group = file.removesuffix(".h").removeprefix("heif_")
        origin = loc(API + file, c.location.line)
        kind, name = c.kind.name, c.spelling
        source = data[API + file].encode()
        text = compact(source[c.extent.start.offset:c.extent.end.offset].decode())
        if file == "heif_cxx.h":
            if kind == "CLASS_DECL" and c.is_definition():
                if c.semantic_parent.kind.name == "CLASS_DECL":
                    name = c.semantic_parent.spelling + "::" + name
                tables["cpp"].append(api_row("C++", "class", name, "class " + name, origin))
            if kind in {"CXX_METHOD", "CONSTRUCTOR", "DESTRUCTOR", "CONVERSION_FUNCTION"}:
                if c.access_specifier.name != "PUBLIC" or c.lexical_parent.kind.name != "CLASS_DECL":
                    continue
                group = c.semantic_parent.spelling
                if c.semantic_parent.semantic_parent.kind.name == "CLASS_DECL":
                    group = c.semantic_parent.semantic_parent.spelling + "::" + group
                signature = c.displayname + (" const" if c.is_const_method() else "")
                tables["cpp"].append(api_row("C++", group, signature, text.split("{")[0].strip(), origin))
            continue
        if kind in ("FUNCTION_DECL", "VAR_DECL"):
            if group == "experimental":
                # Some candidates have a declaration, but no LIBHEIF_API marker.
                marker = source.splitlines()[c.location.line - 2].strip()
                label = "实验函数" if marker == b"LIBHEIF_API" else "扩展声明"
            elif kind == "VAR_DECL" and group == "plugin":
                label = "扩展声明"
            else:
                label = "C 数据" if kind == "VAR_DECL" else "C 函数"
            tables["api"].append(api_row(label, group, name, text, origin))
        elif kind in ("TYPEDEF_DECL", "STRUCT_DECL", "ENUM_DECL", "UNION_DECL"):
            if not name or name.startswith("("):
                continue
            if kind == "TYPEDEF_DECL":
                if c.underlying_typedef_type.get_declaration().spelling == name:
                    continue
                label = "C 别名"
            else:
                label = "C 枚举" if kind == "ENUM_DECL" else "C 结构"
                text = text.split("{")[0].strip()
                if not c.is_definition():
                    if name in types:
                        continue
                    text += "（不透明）"
            types[name] = api_row(label, group, name, text, origin)
        elif kind == "ENUM_CONSTANT_DECL":
            tables["types"].append(api_row("C 枚举值", group, name,
                                            f"{c.semantic_parent.spelling} = {c.enum_value}", origin))
        elif kind == "FIELD_DECL":
            owner = c.semantic_parent.spelling
            if owner.startswith("(anonymous"):
                owner = "heif_encoder_parameter"
                text = "union 成员 " + name
            elif owner.startswith("(unnamed"):
                owner = "heif_encoder_parameter." + members[c.semantic_parent.location.line]
            if owner.endswith(("_options", "_options_ext", "_parameters", "_limits", "_params")) or \
                    owner.startswith("heif_encoder_parameter"):
                default = defaults.get((owner, name))
                if default:
                    text += " / 默认 " + default
                tables["config"].append(option_field(group, owner, name, text, origin))
            else:
                label = "C 回调" if "(*" in text.replace(" ", "") else "C 字段"
                tables["types"].append(api_row(label, group, owner + "." + name, text, origin))
    tables["types"].extend(types.values())


def verify_exports(rows, library):
    expected = {r.name for r in rows if r.kind in ("C 函数", "C 数据")}
    nm = subprocess.check_output(["nm", "-D", "--defined-only", str(library)], text=True)
    exported = {s.split()[-1].split("@")[0] for s in nm.splitlines()
                if s.split()[-1].startswith("heif_")}
    if expected != exported:
        raise ValueError(f"libheif exports differ. Missing {expected-exported}, extra {exported-expected}")
    print(f"Matched {len(expected)} public symbols against the upstream reference")


def bindings(data):
    """Additional source-distributed bindings outside the installed C headers."""
    def record(kind, group, name, text):
        return Row(kind, group, name, text, "未实现", "未验证", "需要兼容绑定测试", "",
                   "P12", loc(file, i))

    file = "go/heif/heif.go"
    scope = ""
    for i, line in enumerate(data[file].splitlines(), 1):
        if line.startswith("const ("):
            scope = "const"
        if line.startswith(("}", ")")):
            scope = ""
        m = re.match(r"type ([A-Z]\w*) (.+)", line)
        if m:
            scope = m[1] if m[2] == "struct {" else ""
            yield record("Go 类型", "heif", m[1], line)
        m = re.match(r"func (?:\(\w+ \*?(\w+)\) )?([A-Z]\w*)\(", line)
        if m:
            yield record("Go 接口", m[1] or "heif", m[2], line.rstrip(" {"))
        m = re.match(r"\s+([A-Z]\w*)\b", line)
        if scope and m:
            yield record("Go 常量" if scope == "const" else "Go 字段", scope, m[1], line.strip())

    file = API + "heif_emscripten.h"
    group = ""
    for i, line in enumerate(data[file].splitlines(), 1):
        m = re.match(r'\s*(?:EXPORT_HEIF_FUNCTION\((\w+)|emscripten::function\("(\w+)")', line)
        if m:
            yield record("JS 接口", "Embind", m[1] or m[2], line.strip())
        m = re.match(r'\s*emscripten::(enum_|class_|value_object)<.*?>\("(\w+)"', line)
        if m:
            group = m[2]
            yield record("JS 类型", "Embind", group, m[1])
        m = re.match(r'\s*\.(value|field)\("(\w+)"', line)
        if m:
            yield record("JS 成员", group, m[2], line.strip())
    file = "post.js"
    for i, line in enumerate(data[file].splitlines(), 1):
        m = re.match(r"(?:var )?(Heif\w+)(?:\.prototype\.([a-z]\w*))? = function", line)
        if m:
            yield record("JS 接口", m[1], m[2] or "constructor", line.rstrip(" {"))
        if line.startswith("var fourcc = function"):
            yield record("JS 接口", "Module", "fourcc", line.rstrip(" {"))
