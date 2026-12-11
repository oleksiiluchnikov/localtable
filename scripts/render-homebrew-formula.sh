#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 3 ]]; then
    echo "Usage: $0 <version> <sha256> <repository-url>" >&2
    exit 1
fi

version="$1"
sha256="$2"
repository="${3%/}"

cat <<EOF
class Localtable < Formula
  desc "Local cache with an Airtable adapter"
  homepage "${repository}"
  url "${repository}/archive/v${version}.tar.gz"
  sha256 "${sha256}"
  license "MIT"

  depends_on "rust" => :build

  def install
    system "cargo", "install", *std_cargo_args(root: prefix), "--locked", "--path", ".", "--bin", "localtable"
  end

  test do
    assert_match "localtable", shell_output("#{bin}/localtable --help")
  end
end
EOF
