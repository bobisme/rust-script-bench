(define (run depth items)
  (if (< depth 0)
      (let ((level (- -1 depth)))
        (host-command level (+ 200 level))
        0)
      (begin
        (host-command depth (+ 100 depth))
        (if (= depth (car items)) -1 0))))
