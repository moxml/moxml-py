"""OR13 RFC 9231bis classical XML Signature vectors (moxml-rs#96).

The 24 fixtures cover RSA PKCS#1 v1.5, ECDSA, fixed RSA-PSS SHA-2/SHA-3
URIs and C14N 1.0/1.1 comment variants. They sign the Payload subtree
under an unsigned Envelope root, so the hardened root-coverage policy
reports overall ``valid: false`` while ``signature_valid`` and all
reference digests are true.

On moxml-py 0.1.9 (moxml-rs 0.1.23) the eight fixed RSA-PSS
(``*-rsa-MGF1``) URIs are not registered yet and raise
``Unknown signature_method algorithm``. Once the moxml-rs dependency
contains moxml/moxml-rs#96 this test automatically requires all 24 to
verify.
"""

import json
from pathlib import Path

import moxml

FIXTURES = Path(__file__).parent / "fixtures" / "or13_rfc9231bis"
MANIFEST = FIXTURES / "xml-signatures.json"


def _vectors():
    return json.loads(MANIFEST.read_text(encoding="utf-8"))["vectors"]


def test_or13_classical_vectors_and_unsupported_fixed_pss_uris():
    vectors = _vectors()
    assert len(vectors) == 24

    verified = []
    unsupported = []
    for vector in vectors:
        xml = (FIXTURES / vector["file"]).read_text(encoding="utf-8")
        key = moxml.Key.from_pem(vector["public_key_pem"])
        try:
            result = moxml.verify_signature(xml, key)
        except ValueError as error:
            if "Unknown signature_method algorithm" in str(error):
                unsupported.append(vector["file"])
                continue
            raise
        if result["signature_count"] == 0 or not result["signatures"]:
            if "Unknown signature_method algorithm" in str(result.get("error", "")):
                unsupported.append(vector["file"])
                continue
        assert result["signature_count"] == 1, vector["file"]
        single = result["signatures"][0]
        if (single.get("error") or "").find("Unknown signature_method algorithm") >= 0:
            unsupported.append(vector["file"])
            continue
        assert single["signature_valid"] is True, vector["file"]
        assert single["references"], vector["file"]
        assert all(ref["valid"] for ref in single["references"]), vector["file"]
        # Unsigned Envelope root: hardening requires root coverage for
        # the overall valid flag.
        assert result["valid"] is False, vector["file"]
        verified.append(vector["file"])

    # Only the eight fixed RSA-PSS SHA-2/SHA-3 URIs may be unsupported
    # until moxml-rs#96 lands in the moxml crate dependency.
    assert len(verified) + len(unsupported) == 24
    assert all("rsa-MGF1" in name for name in unsupported), unsupported
    assert len(verified) in (16, 24), (
        f"unexpected classical support: {len(verified)}/24, "
        f"unsupported={unsupported}"
    )
    if unsupported:
        assert len(verified) == 16 and len(unsupported) == 8


def test_classical_wrapping_and_tampering_are_rejected():
    vector = _vectors()[0]
    xml = (FIXTURES / vector["file"]).read_text(encoding="utf-8")
    key = moxml.Key.from_pem(vector["public_key_pem"])

    duplicate = xml.replace(
        "<ds:Signature", '<Payload Id="payload"/><ds:Signature'
    )
    result = moxml.verify_signature(duplicate, key)
    single = result["signatures"][0]
    assert result["valid"] is False
    assert single["signature_valid"] is False
    assert single["references"] == []

    tampered = xml.replace("Hello, XML security!", "Hello, XML tampering!")
    result = moxml.verify_signature(tampered, key)
    single = result["signatures"][0]
    assert result["valid"] is False
    assert single["signature_valid"] is True
    assert [ref["valid"] for ref in single["references"]] == [False]
