(define (dependencies row) (cdr (cdr (cdr row))))

(define (mark-dependencies deps seen)
  (if (null? deps)
      seen
      (mark-dependencies (cdr deps)
        (if (member (car deps) seen) seen (cons (car deps) seen)))))

(define (mark-needed reverse-items seen)
  (if (null? reverse-items)
      seen
      (let ((row (car reverse-items)))
        (mark-needed (cdr reverse-items)
          (if (member (car row) seen)
              (mark-dependencies (dependencies row) seen)
              seen)))))

(define (run release items)
  (let* ((backward (reverse items))
         (needed (mark-needed backward (list (car (car backward))))))
    (let loop ((rest items) (actions '()))
      (if (null? rest)
          (reverse actions)
          (let* ((row (car rest))
                 (target (car row))
                 (standard (car (cdr row)))
                 (optimized (car (cdr (cdr row)))))
            (loop (cdr rest)
              (if (member target needed)
                  (cons (cons target
                              (cons (if (and (= release 1) (not (string=? optimized "")))
                                        optimized
                                        standard)
                                    (dependencies row)))
                        actions)
                  actions)))))))
