(define (run n items)
  (let* ((handler (quotient n 2))
         (kind (+ (modulo handler 4) 1)))
    (for-each
     (lambda (event)
       (if (= (car event) kind)
           (host-command (cadr event) (+ (* (+ handler 1) 100) (* kind 10) (car (cddr event))))))
     items)
    (if (= (modulo n 2) 1) -1 0)))
