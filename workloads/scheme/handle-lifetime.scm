(define (run n items)
  (let loop ((rest items) (count 0))
    (if (null? rest)
        count
        (let ((token (caar rest)))
          (host-command token (host-lookup token -10))
          (loop (cdr rest) (+ count 1))))))
