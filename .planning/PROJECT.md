# Kehto Rust

## What this is

A Rust port of kehto/web for developers building Nostr applet hosts. A host should be able to change its window manager, native webview or provider without changing how it verifies artifacts, routes messages or enforces grants. A future kernlize/rust shell is a consumer.

## Core value

Developers working on both implementations should recognize the same package boundaries, operations and wire results.

## Requirements

The port includes the protocol kernel, policies, artifact verification, browser projection, reference services, mocks, conformance tools and an opinionated example. The port has its own manual, API reference, CI and release workflow.

## Out of scope

Paja awaits rustic-applesauce. Shared documentation hosting and an application-specific native webview are deferred. The delivery boundary is a pushed source branch and review. Publishing a crate version is a separate release decision.

## Key decisions

Mirror the web packages in a Cargo workspace. Keep browser code at the edge, including the code inside the verified document. Use the same signed fixtures from both languages. Keep fixture provenance and contract revisions alongside the tests.
