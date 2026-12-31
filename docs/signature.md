# XML Signature in moxml-py

moxml-py binds the moxml-rs XML Signature layer (`moxml.Key`,
`moxml.sign_xml`, `Document.sign` / `Document.sign_and_attach`,
`moxml.verify_signature`). This note records the classical conformance
baseline and unsupported security faces as of moxml-py 0.1.9
(moxml-rs 0.1.23).

## OR13 classical XML Signature vectors

`tests/test_classical_vectors.py` runs the 24 OR13
`rfc9231bis-test-vectors` classical XML Signature fixtures vendored under
`tests/fixtures/or13_rfc9231bis/` (RSA PKCS#1 v1.5, ECDSA, fixed RSA-PSS
SHA-2/SHA-3 URIs, and C14N 1.0-with-comments / C14N 1.1 / C14N
1.1-with-comments variants).

Measured on moxml-py 0.1.9 / moxml-rs 0.1.23:

- **16 / 24** fixtures verify cryptographically (`signature_valid: true`
  and every reference digest valid): RSA PKCS#1 v1.5, ECDSA, and the
  C14N comment/1.1 variants.
- **8 / 24** fixed RSA-PSS fixtures (`xml/13..20`,
  `http://www.w3.org/2007/05/xmldsig-more#sha{224,256,384,512}-rsa-MGF1`
  and `#sha3-{224,256,384,512}-rsa-MGF1`) are unsupported in
  moxml-rs 0.1.23 and report
  `Unknown signature_method algorithm: …`. The moxml-rs RSA-PSS
  registration is tracked in
  [moxml/moxml-rs#96](https://github.com/moxml/moxml-rs/issues/96); once
  the dependency includes that fix, the test requires all 24/24 to
  verify.
- OR13 fixtures sign the `Payload` subtree under an unsigned `Envelope`
  root. moxml-rs/Python keep the wrapping-hardening root-coverage policy,
  so `valid` is `false` with `signature_valid: true` and valid
  references; callers verifying a deliberate subtree signature check
  `signature_valid` plus every reference's `valid` flag.
- Duplicate-Id injection after signing is rejected (`valid: false`,
  `signature_valid: false`, no references); payload tampering leaves
  `signature_valid: true` with a failed reference digest.

## Unsupported security faces (explicit decisions)

- **XML Encryption 1.1 / ML-KEM XML Encryption**: not bound in
  moxml-py/moxml-rs; implemented Ruby-first in `moxml-ruby`.
- **XAdES baseline profiles / RenewedDigestsV2**: not bound in
  moxml-py/moxml-rs; implemented Ruby-first in `moxml-ruby`.
- **Post-quantum ML-DSA/SLH-DSA + SignatureContext**: implemented in
  moxml-rs after 0.1.23; moxml-py exposes them once its `moxml`
  dependency is bumped to the release containing that work.

These gaps are recorded in `moxml/moxml-rs#96` and the cross-runtime
security coverage table in `moxml-ruby` `docs/signature/runtime-coverage.md`.
