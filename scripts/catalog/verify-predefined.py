#!/usr/bin/env python3

"""Verify the predefined catalog against its checked-in audit. Requires PyYAML."""

import argparse
from collections import Counter
from itertools import chain
from pathlib import Path

import yaml


class CatalogLoader(yaml.SafeLoader):
    def construct_mapping(self, node, deep=False):
        mapping = super().construct_mapping(node, deep)
        if len(mapping) != len(node.value):
            raise ValueError(f"Duplicate mapping key at line {node.start_mark.line + 1}")
        return mapping


def reference(document):
    metadata = document["metadata"]
    return f'{metadata["namespace"]}/{metadata["name"]}@{metadata["revision"]}'


def has_rate(book):
    return isinstance(book, dict) and any(
        isinstance(rate, dict) and "amount" in rate for rate in book.values()
    )


def model_price(model, models):
    price = model["set"].get("price")
    if "use" not in model or price == "unknown":
        return price

    base = model["use"]
    if any(source["use"] == base for source in model.get("fallback", {}).get("price", [])):
        return price
    inherited = model_price(models[base], models)
    if price is None:
        return inherited
    return {**inherited, **price} if isinstance(inherited, dict) else price


def verify(folder):
    audit = yaml.load((folder / "_catalog.yaml").read_text(), Loader=CatalogLoader)
    expected = audit["counts"]
    counts = Counter()
    providers = {}
    models = {}
    parameter_models = operation_profiles = parameters = 0
    for path in sorted((folder / "providers").glob("*.yaml")):
        with path.open() as stream:
            provider, *bundle = yaml.load_all(stream, Loader=CatalogLoader)
        provider_ref = reference(provider)
        assert provider["kind"] == "Provider" and provider["metadata"]["namespace"] == path.stem
        assert provider_ref not in providers, provider_ref
        providers[provider_ref] = provider
        members = set(provider["set"]["models"].values())
        assert members <= {reference(model) for model in bundle}, provider_ref
        counts["modelSelections"] += len(members)
        upstream_names = set()
        for model in bundle:
            ref = reference(model)
            patch = model["set"]
            upstream = patch["model"]
            assert model["kind"] == "Model" and patch["provider"] == provider_ref, ref
            assert ref not in models and upstream not in upstream_names, ref
            models[ref] = model
            upstream_names.add(upstream)
            counts["rules"] += len(model.get("rules", {}))
            operation_names = {"audio_speech": "speech", "audio_transcription": "transcription"}
            operations = {operation_names.get(op, op) for op in patch.get("operations", [])}
            contract = patch.get("request", {}).get("parameters", {})
            assert contract.keys() <= operations, ref
            if contract:
                parameter_models += 1
                operation_profiles += len(contract)
                parameters += sum(map(len, contract.values()))

    counts["providerFiles"] = len(providers)
    counts["modelDocuments"] = len(models)

    bases = {}
    for path in sorted((folder / "models").glob("*.yaml")):
        with path.open() as stream:
            model = yaml.load(stream, Loader=CatalogLoader)
        ref = reference(model)
        assert model["kind"] == "Model" and model["set"]["provider"] in providers, ref
        assert model["metadata"]["namespace"] == "base-models", ref
        assert model["metadata"]["name"] == path.stem, ref
        assert ref not in bases and ref not in models, ref
        bases[ref] = model
        assert has_rate(model["set"].get("price")) or any(
            has_rate(rule["set"].get("price")) for rule in model.get("rules", {}).values()
        ), ref
    counts["baseModelDocuments"] = len(bases)
    counts["basePricingRules"] = sum(len(base.get("rules", {})) for base in bases.values())

    ids = set()
    for document in chain(providers.values(), models.values(), bases.values()):
        numbered = int(document["metadata"]["id"])
        assert 0 < numbered < 2**64 and numbered not in ids, reference(document)
        ids.add(numbered)

    definitions = {**models, **bases}
    unpriced = set()
    for model in models.values():
        price = model_price(model, definitions)
        if not price or price == "unknown":
            counts["unknownBasePrice"] += 1
        rules = model.get("rules", {})
        books = [price, *(rule["set"].get("price") for rule in rules.values())]
        if not any(map(has_rate, books)):
            unpriced.add((model["metadata"]["namespace"], model["set"]["model"]))

    for key in ("providerFiles", "modelDocuments", "baseModelDocuments", "basePricingRules", "modelSelections"):
        assert counts[key] == expected[key], key
    assert set(audit["registryModels"].values()) <= models.keys()

    enrichment = audit["enrichment"]
    model_bases = enrichment["modelBases"]
    unresolved = model_bases["unresolvedIdentities"]
    assert unresolved.keys() <= models.keys()
    links = Counter()
    for ref, model in models.items():
        if ref in unresolved:
            assert model["set"]["model"] == unresolved[ref] and "use" not in model, ref
        else:
            base = model.get("use")
            assert base in bases, ref
            sources = model.get("fallback", {}).get("price", [])
            assert sources and sources[-1]["use"] == base and sources[-1]["estimate"], ref
            links[base] += 1
    assert model_bases["linkedProviderModels"] == sum(links.values())
    assert model_bases["baseDefinitions"] == len(bases)
    for ref, identity in model_bases["sharedIdentities"].items():
        assert links[ref] == identity["providerEntries"], ref

    reference_prices = enrichment["modelReferencePrices"]["models"]
    for ref, entry in reference_prices.items():
        if base := entry.get("base"):
            assert models[ref]["use"] == base and base in bases, ref
            price = bases[base]["set"]["price"]
            assert has_rate(price), ref
            assert all(
                rate["estimate"] and rate["source"] == entry["source"]
                for rate in price.values()
            ), ref
    if pruning := enrichment.get("catalogPruning"):
        removed = pruning["removed"]
        assert not removed.keys() & models.keys(), removed.keys() & models.keys()
        assert pruning["removedModelDocuments"] == len(removed)
        assert pruning["removedModelSelections"] == sum(entry["listed"] for entry in removed.values())
    review = enrichment["coverageReview"]
    audited_gaps = {
        (provider, model)
        for provider, entries in review["unpricedModels"].items()
        for model in entries
    }
    assert unpriced == audited_gaps, (unpriced - audited_gaps, audited_gaps - unpriced)
    assert counts["rules"] == review["counts"]["rules"]
    assert counts["unknownBasePrice"] == review["counts"]["unknownBasePrice"]
    assert len(unpriced) == review["counts"]["withoutMappedPrice"]
    summary = enrichment["requestParameterImport"]["summary"]
    assert (parameter_models, operation_profiles, parameters) == (
        summary["models"],
        summary["operationProfiles"],
        summary["parameters"],
    )
    rule_count = counts["rules"] + counts["basePricingRules"]
    print(f"{len(providers)} providers, {len(models)} provider models, {len(bases)} base models, {rule_count} rules")
    print(f"{parameters} request parameters across {parameter_models} models")
    print(f"{len(unpriced)} models without a mapped price, all recorded in the audit")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, nargs="?", default=Path("libs/llms"))
    verify(parser.parse_args().folder)
