package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"time"

	"go-hep.org/x/hep/groot"
	"go-hep.org/x/hep/groot/riofs"
	"go-hep.org/x/hep/groot/rtree"
)

type record struct {
	Engine   string   `json:"engine"`
	Case     string   `json:"case"`
	MedianMs *float64 `json:"median_ms"`
	Checksum float64  `json:"checksum"`
	Status   string   `json:"status"`
}

func f64At(i int) float64 {
	return float64(i)*0.5 + 1.25
}

func i32At(i int) int32 {
	return int32((i * 13) % 997)
}

func emit(engine, caseName string, medianMs float64, checksum float64, status string) {
	rec := record{
		Engine:   engine,
		Case:     caseName,
		Checksum: checksum,
		Status:   status,
	}
	if status == "ok" {
		ms := medianMs
		rec.MedianMs = &ms
	} else {
		rec.Checksum = 0.0
	}
	b, err := json.Marshal(rec)
	if err != nil {
		fmt.Fprintf(os.Stderr, "json marshal error: %v\n", err)
		return
	}
	fmt.Println(string(b))
}

func runTimed(warmup, runs int, fn func() (float64, error)) (float64, float64, error) {
	var cs float64
	for i := 0; i < warmup; i++ {
		var err error
		cs, err = fn()
		if err != nil {
			return 0, 0, err
		}
	}
	times := make([]float64, 0, runs)
	for i := 0; i < runs; i++ {
		t0 := time.Now()
		var err error
		cs, err = fn()
		if err != nil {
			return 0, 0, err
		}
		times = append(times, float64(time.Since(t0).Nanoseconds())/1e6)
	}
	sort.Float64s(times)
	return times[len(times)/2], cs, nil
}

func readF64(path string, rng *[2]int64) (float64, error) {
	f, err := groot.Open(path)
	if err != nil {
		return 0, err
	}
	defer f.Close()
	obj, err := f.Get("bench")
	if err != nil {
		return 0, err
	}
	tree := obj.(rtree.Tree)
	var v float64
	rvars := []rtree.ReadVar{{Name: "v_f64", Value: &v}}
	opts := []rtree.ReadOption{}
	if rng != nil {
		opts = append(opts, rtree.WithRange(rng[0], rng[1]))
	}
	r, err := rtree.NewReader(tree, rvars, opts...)
	if err != nil {
		return 0, err
	}
	defer r.Close()
	var sum float64
	err = r.Read(func(ctx rtree.RCtx) error {
		sum += v
		return nil
	})
	return sum, err
}

func readVecF64(path string) (float64, error) {
	f, err := groot.Open(path)
	if err != nil {
		return 0, err
	}
	defer f.Close()
	obj, err := f.Get("bench")
	if err != nil {
		return 0, err
	}
	tree := obj.(rtree.Tree)
	var v []float64
	rvars := []rtree.ReadVar{{Name: "v_vec", Value: &v}}
	r, err := rtree.NewReader(tree, rvars)
	if err != nil {
		return 0, err
	}
	defer r.Close()
	var count int64
	err = r.Read(func(ctx rtree.RCtx) error {
		count += int64(len(v))
		return nil
	})
	return float64(count), err
}

func readString(path string) (float64, error) {
	f, err := groot.Open(path)
	if err != nil {
		return 0, err
	}
	defer f.Close()
	obj, err := f.Get("bench")
	if err != nil {
		return 0, err
	}
	tree := obj.(rtree.Tree)
	var s string
	rvars := []rtree.ReadVar{{Name: "v_str", Value: &s}}
	r, err := rtree.NewReader(tree, rvars)
	if err != nil {
		return 0, err
	}
	defer r.Close()
	var total int64
	err = r.Read(func(ctx rtree.RCtx) error {
		total += int64(len(s))
		return nil
	})
	return float64(total), err
}

type writeRow struct {
	V_f64 float64 `groot:"v_f64"`
	V_i32 int32   `groot:"v_i32"`
}

func writeScalars(outPath string, opts []riofs.FileOption, f64s []float64, i32s []int32) (float64, error) {
	f, err := groot.Create(outPath, opts...)
	if err != nil {
		return 0, err
	}
	var row writeRow
	wvars := rtree.WriteVarsFromStruct(&row)
	t, err := rtree.NewWriter(f, "bench", wvars)
	if err != nil {
		_ = f.Close()
		return 0, err
	}
	for i := range f64s {
		row.V_f64 = f64s[i]
		row.V_i32 = i32s[i]
		if _, err := t.Write(); err != nil {
			_ = t.Close()
			_ = f.Close()
			return 0, err
		}
	}
	if err := t.Close(); err != nil {
		_ = f.Close()
		return 0, err
	}
	if err := f.Close(); err != nil {
		return 0, err
	}
	return float64(len(f64s)), nil
}

func main() {
	fixtures := flag.String("fixtures", "/tmp/oxyroot-compare/fixtures", "fixtures dir")
	workdir := flag.String("workdir", "/tmp/oxyroot-compare", "work dir")
	warmup := flag.Int("warmup", 1, "warmup iterations")
	runs := flag.Int("runs", 7, "timed iterations")
	flag.Parse()

	readCases := []struct {
		name string
		file string
		rng  *[2]int64
	}{
		{"read_f64_128mb", "f64_128mb.root", nil},
		{"read_f64_32mb_lz4", "f64_32mb_lz4.root", nil},
		{"read_f64_32mb_zstd", "f64_32mb_zstd.root", nil},
		{"read_slice_tail", "slice_1m.root", &[2]int64{999_000, 1_000_000}},
	}
	for _, tc := range readCases {
		p := filepath.Join(*fixtures, tc.file)
		ms, cs, err := runTimed(*warmup, *runs, func() (float64, error) {
			return readF64(p, tc.rng)
		})
		if err != nil {
			emit("groot", tc.name, 0, 0, fmt.Sprintf("N/A: %v", err))
		} else {
			emit("groot", tc.name, ms, cs, "ok")
		}
	}

	cont := filepath.Join(*fixtures, "containers.root")
	if ms, cs, err := runTimed(*warmup, *runs, func() (float64, error) {
		return readVecF64(cont)
	}); err != nil {
		emit("groot", "read_vec_f64", 0, 0, fmt.Sprintf("N/A: %v", err))
	} else {
		emit("groot", "read_vec_f64", ms, cs, "ok")
	}

	if ms, cs, err := runTimed(*warmup, *runs, func() (float64, error) {
		return readString(cont)
	}); err != nil {
		emit("groot", "read_string", 0, 0, fmt.Sprintf("N/A: %v", err))
	} else {
		emit("groot", "read_string", ms, cs, "ok")
	}

	const nWrite = 500_000
	f64s := make([]float64, nWrite)
	i32s := make([]int32, nWrite)
	for i := 0; i < nWrite; i++ {
		f64s[i] = f64At(i)
		i32s[i] = i32At(i)
	}

	writeCases := []struct {
		name string
		opts []riofs.FileOption
	}{
		{"write_scalars_none", []riofs.FileOption{riofs.WithoutCompression()}},
		{"write_scalars_lz4", []riofs.FileOption{riofs.WithLZ4(4)}},
		{"write_scalars_zstd", []riofs.FileOption{riofs.WithZstd(5)}},
	}
	for _, tc := range writeCases {
		out := filepath.Join(*workdir, "out_groot_"+tc.name+".root")
		ms, cs, err := runTimed(*warmup, *runs, func() (float64, error) {
			return writeScalars(out, tc.opts, f64s, i32s)
		})
		_ = os.Remove(out)
		if err != nil {
			emit("groot", tc.name, 0, 0, fmt.Sprintf("N/A: %v", err))
		} else {
			emit("groot", tc.name, ms, cs, "ok")
		}
	}
}
