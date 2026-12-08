(define (run n items)
  (let loop ((rest items) (index n) (edits 0))
    (if (null? rest)
        edits
        (let ((tile (car rest)))
          (if (and (>= tile 250) (= (modulo index 7) 0))
              (begin
                (host-command index (- tile 128))
                (loop (cdr rest) (+ index 1) (+ edits 1)))
              (loop (cdr rest) (+ index 1) edits))))))
