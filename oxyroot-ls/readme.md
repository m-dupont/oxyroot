# oxyroot-ls

List the keys, `TTree` branch schemas, and `TH1D` histogram summaries in a `.root` file.

## Install

```bash
cargo install oxyroot-ls
```

## Usage

```bash
oxyroot-ls --file test_suite/create_root_files_with_root/t04_01_write_tree_points.root
```

## Example output

```text
=== "test_suite/create_root_files_with_root/t04_01_write_tree_points.root" ===
> TTree name='myTree' (title='')
> Data in myTree:
name                           | typename                       | interpretation
-------------------------------+-------------------------------+-------------------------------
points                         | Point                          | Point
x                              | int32_t                        | i32
y                              | int32_t                        | i32
```

For `TH1D` keys, `oxyroot-ls` prints a summary line:

```text
> TH1D name='h_smoke' (title='Smoke Hist')
> TH1D 'h_smoke': nbins=4, range=[0, 4], entries=2, mean=1.5, std_dev=1, integral=2
```
