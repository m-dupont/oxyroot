# CLI Tools (`oxyroot-ls` & `oxyroot-dump`)

`oxyroot` ships two companion command-line utilities.

## `oxyroot-ls`

Lists every key in a `.root` file (recursively traversing `TDirectoryFile` subdirectories), displaying branch schemas for `TTree` keys and statistical summaries for `TH1D` keys:

```bash
oxyroot-ls --file path/to/file.root
```

Example output on a mixed file:

```text
=== "smoke.root" ===
> TH1D name='h_smoke' (title='Smoke Hist')
> TH1D 'h_smoke': nbins=4, range=[0, 4], entries=2, mean=1.5, std_dev=1, integral=2
> TTree name='t_smoke' (title='Smoke Tree')
> Data in t_smoke:
name                           | typename                       | interpretation
-------------------------------+-------------------------------+-------------------------------
v                              | int32_t                        | i32
```

## `oxyroot-dump`

Streams and prints all entries of every `TTree` in a `.root` file (non-`TTree` keys such as `TH1D` are skipped cleanly):

```bash
oxyroot-dump --file path/to/file.root
```
