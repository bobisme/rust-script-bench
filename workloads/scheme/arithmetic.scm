(define (run n items)
  (let loop ((i 0) (acc 0))
    (if (= i n)
        acc
        (loop (+ i 1) (modulo (+ (* acc 31) i) 65521)))))
