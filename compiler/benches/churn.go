// Reference workload for the native throughput benchmark.
package main

import "fmt"

type Entry struct{ value int64 }

func main() {
	keep := make([]*Entry, 0)
	for i := int64(0); i < 1024; i++ {
		keep = append(keep, &Entry{i})
	}
	for i := int64(0); i < 2400000; i++ {
		keep[i%1024] = &Entry{i}
	}
	var sum int64
	for _, item := range keep {
		sum += item.value
	}
	fmt.Println(sum)
}
