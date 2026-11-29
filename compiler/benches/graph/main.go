// Go reference for the concurrent live-graph workload in runtime/heap_bench.c.
package main

import (
	"bytes"
	"fmt"
	"os"
	"runtime"
	"runtime/debug"
	"strconv"
	"testing"
)

type node struct {
	text  string
	next  *node
	index int64
}

type outcome struct {
	ok    bool
	value *node
}

var result *outcome

func main() {
	if len(os.Args) != 3 {
		panic("expected payload size in MiB and GC mode")
	}
	mib, err := strconv.Atoi(os.Args[1])
	if err != nil || mib < 1 || mib > 8192 {
		panic("expected 1..8192 MiB")
	}
	mode := os.Args[2]
	if mode != "deferred" && mode != "scheduled" && mode != "forced" && mode != "collect-live" && mode != "collect-half" {
		panic("invalid GC mode")
	}
	n := mib * 256
	var nodes []*node
	text := bytes.Repeat([]byte{'a'}, 4096)
	var prior *node
	for i := 0; i < n; i++ {
		text[0] = byte('a' + i%26)
		prior = &node{text: string(text), next: prior}
		nodes = append(nodes, prior)
	}
	runtime.GC()
	if mode == "deferred" {
		debug.SetGCPercent(-1)
	}
	// The Go benchmark clock uses QueryPerformanceCounter for sub-tick Windows workloads.
	var timer testing.B
	var base, after runtime.MemStats
	runtime.ReadMemStats(&base)
	if mode == "collect-live" || mode == "collect-half" {
		step := 1
		if mode == "collect-half" {
			step = 2
			var previous *node
			for i := 0; i < n; i += 2 {
				nodes[i].next = previous
				previous = nodes[i]
				nodes[i+1] = nil
			}
		}
		timer.StartTimer()
		runtime.GC()
		elapsed := timer.Elapsed()
		runtime.ReadMemStats(&after)
		if after.NumGC != base.NumGC+1 {
			panic("expected one complete collection")
		}
		var sum int64
		var previous *node
		for i := 0; i < n; i += step {
			if nodes[i] == nil || nodes[i].next != previous {
				panic("lost graph edge")
			}
			sum += int64(len(nodes[i].text))
			previous = nodes[i]
		}
		if sum != int64(n/step)*4096 {
			panic("incorrect retained payload")
		}
		freed := int64(base.HeapAlloc) - int64(after.HeapAlloc)
		if step == 2 && freed < int64(n/2)*4096 {
			panic("discarded payload retained")
		}
		fmt.Printf("mode=%s payload_MiB=%d elapsed_ms=%.6f retained=%d reclaimed_bytes=%d heap_inuse_before=%d heap_inuse_after=%d checksum=%d\n",
			mode, mib, float64(elapsed)/1e6, n/step, freed, base.HeapInuse, after.HeapInuse, sum)
		runtime.KeepAlive(nodes)
		return
	}
	var sum int64
	ops := 4 * n
	timer.StartTimer()
	var done chan struct{}
	if mode == "forced" {
		done = make(chan struct{})
		go func() { runtime.GC(); close(done) }()
	}
	for i := 0; i < ops; i++ {
		a, b := nodes[(int64(i)*8191)%int64(n)], nodes[(i*31+i/n+1)%n]
		a.next = b
		a.index = int64(i)
		if i%64 == 0 {
			result = &outcome{true, b}
		}
		sum += int64(len(b.text))
	}
	if done != nil {
		<-done
	}
	elapsed := timer.Elapsed()
	runtime.ReadMemStats(&after)
	if sum != int64(ops)*4096 || result == nil {
		panic("incorrect graph checksum")
	}
	cycles := after.NumGC - base.NumGC
	if mode == "forced" && cycles == 0 || mode == "deferred" && cycles != 0 {
		panic("unexpected collection count")
	}
	fmt.Printf("mode=%s payload_MiB=%d live_heap_bytes=%d operations=%d elapsed_ms=%.6f cycles=%d pause_total_us=%.1f checksum=%d\n",
		mode, mib, base.HeapAlloc, ops, float64(elapsed)/1e6, cycles, float64(after.PauseTotalNs-base.PauseTotalNs)/1e3, sum)
	period := n
	if n%8191 == 0 {
		period /= 8191
	}
	for i := ops - period; i < ops; i++ {
		a, b := nodes[(int64(i)*8191)%int64(n)], nodes[(i*31+i/n+1)%n]
		if len(a.text) != 4096 || a.next != b || a.index != int64(i) {
			panic("incorrect final graph")
		}
	}
}
