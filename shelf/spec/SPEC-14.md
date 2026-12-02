---
id: "01a2f4b0-2d14-7c14-9d14-5a8b2c4e7f14"
key: "SPEC-14"
meets: ["REQ-7"]
rustdoc: ["docnook::model", "docnook_server::tokens", "docnook_server::tokens::Tokens::grant", "docnook_server::tokens::Grant", "docnook_server::tokens::Grant::may_delete", "docnook_server::tokens::DeleteGrant", "docnook_server::status::respond"]
title: "The token alone decides the space, the actor and the permission to delete"
---
The Space entry of the glossary of the model, and the Security section of the crate doc of `docnook`: which space a call reaches, which actor its entries are written under, and whether it may delete are decided by the token and by nothing a call sends, and a call that may not delete never reaches a use case that deletes.
