(define (run n items)
  (for-each
    (lambda (event)
      (let* ((kind (car event))
             (worker (car (cdr event)))
             (value (car (cdr (cdr event))))
             (pending (host-lookup worker 0))
             (command
               (cond ((and (= kind 1) (= pending 0)) value)
                     ((and (= kind 2) (not (= pending 0))) (+ 1000 value))
                     ((and (= kind 3) (= pending value)) (+ 2000 value))
                     ;; Begin worker departure
                     ((and (= kind 4) (not (= pending 0))) (- pending))
                     ;; End worker departure
                     (else 0))))
        (if (not (= command 0))
            (host-command worker command)
            0)))
    items)
  0)
