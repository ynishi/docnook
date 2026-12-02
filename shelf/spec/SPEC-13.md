---
id: "01a2f4b0-2d13-7c13-9d13-5a8b2c4e7f13"
key: "SPEC-13"
meets: ["REQ-5", "REQ-6"]
rustdoc: ["docnook::model", "docnook_core::app::Location", "docnook_store", "docnook_store::ConnectError", "docnook_store::b2::B2Location", "docnook_store::form", "docnook_store::gcs::GcsLocation", "docnook_store::s3::AwsS3Location"]
title: "Each place keeps the Location contract under its construction conditions"
---
The Location entry of the glossary of the model, and the principle of the port: a place is given as a `Location` only when it keeps every guarantee of the contract, under conditions its adapter states and, where it can, checks when it is built.
