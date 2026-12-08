#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Prints YAP_VERSION=... for $GITHUB_ENV: the [workspace.package] version of the root Cargo.toml. A release tag
# vX.Y.Z must match it. Run from the repository's top.
set -euo pipefail
version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
[ -n "$version" ] || { echo "No [workspace.package] version in Cargo.toml" >&2; exit 1; }
case ${GITHUB_REF:-} in
    refs/tags/v*)
        tag=${GITHUB_REF#refs/tags/v}
        if [ "$tag" != "$version" ]; then
            echo "The tag v$tag does not match the version $version in Cargo.toml" >&2
            exit 1
        fi ;;
esac
echo "YAP_VERSION=$version"
