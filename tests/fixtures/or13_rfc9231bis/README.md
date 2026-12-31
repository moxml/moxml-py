# Vendored OR13 RFC 9231bis classical XML Signature vectors

Source: https://github.com/OR13/rfc9231bis-test-vectors
Commit: 5438aaf24693f82e71c93846f4e2f1d143c2ae2b (2026-12-19)
Draft: draft-eastlake-rfc9231bis-xmlsec-uris-12 (2026-12-16)

This Python subset vendors `xml-signatures.json` and `xml/` verbatim: all
24 classical XML Signature controls (RSA PKCS#1 v1.5, ECDSA, fixed
RSA-PSS SHA-2/SHA-3 URIs, and C14N 1.0-with-comments / C14N 1.1
variants). The broader PQ/XML Encryption subset is vendored in
moxml/moxml-rs under `tests/fixtures/or13_rfc9231bis/`.

All included public keys and signatures are public test material. Never
use them to protect real data.
