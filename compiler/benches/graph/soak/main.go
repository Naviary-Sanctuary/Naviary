// Compare a shared graph under the single-mutator scheduling used by the C service workload.
package main

import (
	"bytes"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"sync"
	"time"
)

type node struct {
	payload string
	next    *node
}

func main() {
	settings := []int{300, 100, 16}
	limits := []int{86400, 8192, 1024}
	if len(os.Args) > 4 {
		panic("expected seconds, payload MiB and actor count")
	}
	for i, arg := range os.Args[1:] {
		n, err := strconv.Atoi(arg)
		if err != nil || n < 1 || n > limits[i] {
			panic("invalid workload size")
		}
		settings[i] = n
	}
	seconds, mib, actors := settings[0], settings[1], settings[2]
	nodes := make([]*node, 0, mib*256)
	payload := bytes.Repeat([]byte{'x'}, 4096)
	var last *node
	for i := 0; i < cap(nodes); i++ {
		last = &node{string(payload), last}
		nodes = append(nodes, last)
	}
	nodes[0].next = last
	runtime.GC()
	var baseline runtime.MemStats
	runtime.ReadMemStats(&baseline)
	if baseline.HeapAlloc < uint64(mib)<<20 {
		panic("requested live payload was not allocated")
	}
	var requests, checksum, maxPause uint64
	var slowest time.Duration
	var buckets [65536]uint64
	seenGC := baseline.NumGC
	nextSample := time.Now().Add(50 * time.Millisecond)
	turn := make([]chan struct{}, actors)
	for i := range turn {
		turn[i] = make(chan struct{}, 1)
	}
	var workers sync.WaitGroup
	workers.Add(actors)
	start := time.Now()
	deadline := start.Add(time.Duration(seconds) * time.Second)
	for id := range turn {
		go func(id int) {
			defer workers.Done()
			state := uint32(id + 1)
			text := bytes.Repeat([]byte{'p'}, 4096)
			next := turn[(id+1)%actors]
			<-turn[id]
			for time.Now().Before(deadline) {
				begin := time.Now()
				var sum uint64
				for i := 0; i < 64; i++ {
					state = state*1664525 + 1013904223
					n := nodes[state%uint32(len(nodes))]
					sum += uint64(len(n.next.payload))
					if i == 0 {
						text[0] = byte('A' + state%26)
						n.payload = string(text)
					}
					n.next = nodes[(state>>8)%uint32(len(nodes))]
				}
				// The C actor yields at the 64th safepoint, before recording completion.
				next <- struct{}{}
				<-turn[id]
				elapsed := time.Since(begin)
				if sum != 64*4096 {
					panic("lost a live edge or string")
				}
				checksum += sum
				requests++
				if elapsed > slowest {
					slowest = elapsed
				}
				bucket := (elapsed.Nanoseconds() + 999) / 1000
				buckets[min(bucket, 65535)]++
				if time.Now().After(nextSample) {
					var stats runtime.MemStats
					runtime.ReadMemStats(&stats)
					if stats.NumGC-seenGC > uint32(len(stats.PauseNs)) {
						panic("GC pause sample interval was too long")
					}
					for cycle := seenGC; cycle < stats.NumGC; cycle++ {
						maxPause = max(maxPause, stats.PauseNs[cycle%uint32(len(stats.PauseNs))])
					}
					seenGC = stats.NumGC
					nextSample = time.Now().Add(50 * time.Millisecond)
				}
			}
			next <- struct{}{}
		}(id)
	}
	turn[0] <- struct{}{}
	workers.Wait()
	elapsed := time.Since(start).Seconds()
	var final runtime.MemStats
	runtime.ReadMemStats(&final)
	if final.NumGC-seenGC > uint32(len(final.PauseNs)) || requests == 0 || checksum != requests*64*4096 {
		panic("invalid final GC sample or checksum")
	}
	for cycle := seenGC; cycle < final.NumGC; cycle++ {
		maxPause = max(maxPause, final.PauseNs[cycle%uint32(len(final.PauseNs))])
	}
	var seen uint64
	for us, count := range buckets {
		seen += count
		if seen >= requests-requests/100 {
			p99 := int64(us)
			if us == 65535 {
				p99 = (slowest.Nanoseconds() + 999) / 1000
			}
			fmt.Printf("seconds=%.2f payload_MiB=%d tasks=%d requests=%d requests_per_sec=%.1f p99_us_upper=%d max_request_us=%.1f max_gc_cycle_pause_us=%.1f cycles=%d checksum=%d\n",
				elapsed, mib, actors, requests, float64(requests)/elapsed, p99, float64(slowest.Nanoseconds())/1e3,
				float64(maxPause)/1e3, final.NumGC-baseline.NumGC, checksum)
			break
		}
	}
	runtime.KeepAlive(nodes)
}
