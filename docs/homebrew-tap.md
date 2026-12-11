# Homebrew formula

Packaging is optional. No tap or publishing destination is assumed.

Render a formula from a tagged source archive:

```sh
repository_url="https://github.com/oleksiiluchnikov/localtable"
tag="v0.1.0"
curl -LsSf "$repository_url/archive/$tag.tar.gz" -o /tmp/localtable.tar.gz
sha256="$(shasum -a 256 /tmp/localtable.tar.gz | cut -d ' ' -f 1)"
bash scripts/render-homebrew-formula.sh "${tag#v}" "$sha256" "$repository_url" > /tmp/localtable.rb
```

The workflow renders an artifact only; it does not push to another repository.
Publish it to an explicitly selected, operator-owned tap if needed.
