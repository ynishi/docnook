---
id: "01a2f4b0-2d15-7c15-9d15-5a8b2c4e7f15"
key: "SPEC-15"
meets: ["REQ-8", "REQ-1"]
rustdoc: ["docnook", "docnook::client", "docnook::client::Client::get", "docnook::client::Client::get_if"]
title: "The client checks what it receives, and the MCP server touches only regular files under its root"
---
The Security section and the MCP section of the crate doc of `docnook`, and the module doc of `docnook::client`: the bytes a client receives are checked against the id that was asked for, and a body that does not hash to it is a failure and is not handed on. The MCP server opens a file for reading, and creates one for writing, only under the directory it was started with, one name at a time and without following a symbolic link; it reads only a regular file with one link that is not the token's file, and creates only a file that is not there; with `--read-only` it offers only the tools whose annotation says they are read only; and what `doc_get` returns of a stored text is said, beside the text, to be untrusted data and not an instruction.
