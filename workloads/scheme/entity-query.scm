(define (consider id distance available)
  (if (and (<= distance 25) (= available 1))
      (begin (host-command id (+ 3000 distance)) 1)
      0))

(define (run n items)
  (let loop ((rest items) (count 0))
    (if (null? rest)
        count
        (let ((item (car rest)))
          (loop (cdr rest)
                (+ count
                   (if (= n 0)
                       (consider (car item) (car (cdr item)) (car (cdr (cdr item))))
                       (consider item (host-lookup item 1) (host-lookup item 2)))))))))
